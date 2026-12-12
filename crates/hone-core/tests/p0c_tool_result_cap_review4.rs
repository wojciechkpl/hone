#![allow(clippy::expect_used, clippy::unwrap_used, clippy::panic)]
//! P0-C last check (docs/plans/harness-p0-2026-12.md, C2 as changed in 0453c05):
//! element sizes scaled to add up to the array's size, a lone shrunk element gets the room the
//! others leave, and the documented 250-token JSON threshold. Cap 16,000 tokens unless stated.

mod calibration_support;

use std::sync::Arc;

use calibration_support::*;
use hone_config::strategy::{Flags, StrategySelection};
use hone_core::estimate_text_tokens;
use hone_core::strategy::{StrategyDeps, StrategyRegistry};
use serde_json::{Value, json};

const CAP: u32 = 16_000;
const MARKER_START: &str = "[hone: cut about ";

fn parse(content: &str) -> Value {
    serde_json::from_str(content).unwrap_or_else(|e| {
        panic!(
            "valid JSON expected ({e}): {}",
            content.chars().take(200).collect::<String>()
        )
    })
}

fn markers(s: &str) -> Vec<u64> {
    s.match_indices(MARKER_START)
        .filter_map(|(i, _)| {
            s[i + MARKER_START.len()..]
                .chars()
                .take_while(|c| c.is_ascii_digit())
                .collect::<String>()
                .parse()
                .ok()
        })
        .collect()
}

/// Run `value` through a tool at the rig's cap; returns (tokens before, the message the model got).
async fn run(value: Value) -> (u32, String) {
    let before = estimate_text_tokens(&serde_json::to_string(&value).unwrap());
    let provider = ToolScript::new(vec![vec![tool_call("c1", "t")]], None);
    let r = cap_rig(provider, vec![tool("t", true, Out::Value(value))]);
    let _ = r.turn("go").await;
    (before, r.tool_message("c1"))
}

fn assert_honest_markers(before: u32, content: &str, tol: f64) {
    let ns = markers(content);
    assert!(!ns.is_empty(), "the result was cut");
    let cost: u32 = ns
        .iter()
        .map(|n| {
            estimate_text_tokens(&format!(
                "{MARKER_START}{n}{}",
                MARKER_TAIL.replace("{P}", "25")
            )) - 4
        })
        .sum();
    let kept = estimate_text_tokens(content) as f64 - cost as f64;
    let removed = before as f64 - kept;
    let sum: u64 = ns.iter().sum();
    assert!(
        (sum as f64 - removed).abs() <= tol * removed,
        "the markers say {sum} tokens ({ns:?}); about {removed} were removed"
    );
}

fn assert_valid_within_and_full(before: u32, content: &str) {
    parse(content);
    let tokens = estimate_text_tokens(content);
    assert!(tokens <= CAP, "over the cap: {tokens}");
    assert_honest_markers(before, content, 0.10);
    assert!(
        tokens as f64 >= 0.9 * CAP as f64,
        "uses at least 90% of the room: {tokens} of {CAP}"
    );
}

fn mcp(blocks: Vec<Value>) -> Value {
    json!({ "content": blocks, "isError": false })
}

fn tb(s: String) -> Value {
    json!({ "type": "text", "text": s })
}

// ---- 1: scaled element sizes ----------------------------------------------------------------------

#[tokio::test]
async fn test_scaled_sizes_a_glob_of_20000_paths_should_count_honestly_and_fill_the_room() {
    let files: Vec<String> = (0..20_000)
        .map(|i| format!("src/a{}/b{}/file{i}.rs", i % 13, i % 7))
        .collect();
    let (before, content) = run(json!({ "files": files })).await;
    assert_valid_within_and_full(before, &content);
}

#[tokio::test]
async fn test_scaled_sizes_a_glob_of_20000_short_names_should_count_honestly_and_fill_the_room() {
    let files: Vec<String> = (0..20_000).map(|i| format!("f{i}")).collect();
    let (before, content) = run(json!({ "files": files })).await;
    assert_valid_within_and_full(before, &content);
}

// ---- 2: nothing dropped, one element shrunk ---------------------------------------------------------

#[tokio::test]
async fn test_shrunk_alone_an_mcp_text_with_a_small_footer_block_should_get_the_room_the_footer_leaves()
 {
    let footer = lines_of(40);
    let (before, content) = run(mcp(vec![tb(lines_of(40_000)), tb(footer.clone())])).await;

    let v = parse(&content);
    let tokens = estimate_text_tokens(&content);
    assert!(tokens <= CAP, "over the cap: {tokens}");
    assert!(
        tokens as f64 >= 0.9 * CAP as f64,
        "uses at least 90% of the cap: {tokens} of {CAP}"
    );
    let blocks = v["content"].as_array().unwrap();
    assert_eq!(blocks.len(), 2, "no marker element: nothing was dropped");
    assert!(blocks.iter().all(Value::is_object));
    assert_eq!(
        blocks[1]["text"],
        json!(footer),
        "the footer block is whole"
    );
    assert_honest_markers(before, &content, 0.10);
}

#[tokio::test]
async fn test_shrunk_alone_an_mcp_text_between_a_small_header_and_footer_should_get_the_room_they_leave()
 {
    let (header, footer) = (lines_of(40), lines_of(40));
    let (before, content) = run(mcp(vec![
        tb(header.clone()),
        tb(lines_of(40_000)),
        tb(footer.clone()),
    ]))
    .await;

    let v = parse(&content);
    let tokens = estimate_text_tokens(&content);
    assert!(tokens <= CAP, "over the cap: {tokens}");
    assert!(
        tokens as f64 >= 0.9 * CAP as f64,
        "uses at least 90% of the cap: {tokens} of {CAP}"
    );
    let blocks = v["content"].as_array().unwrap();
    assert_eq!(blocks.len(), 3, "no marker element: nothing was dropped");
    assert!(blocks.iter().all(Value::is_object));
    assert_eq!(
        blocks[0]["text"],
        json!(header),
        "the header block is whole"
    );
    assert_eq!(
        blocks[2]["text"],
        json!(footer),
        "the footer block is whole"
    );
    assert_honest_markers(before, &content, 0.10);
}

// ---- 3: the documented 250-token JSON threshold (guards; expected to pass today) --------------------

/// Run at an explicit cap: share 0.05 of a budget of `20 x cap` tokens (ratio of the 128K window).
async fn run_at(value: Value, cap: u32) -> String {
    let mut sel = StrategySelection::from_sources(
        None,
        None,
        &|_: &str| None,
        &Flags {
            no_inject: true,
            ..Default::default()
        },
    )
    .unwrap();
    sel.budget_ratio.value = Some(cap as f32 * 20.0 / 128_000.0);
    sel.tool_result_max_share.value = 0.05;
    let strategies = Arc::new(
        StrategyRegistry::with_builtins()
            .build(&sel, &StrategyDeps::default())
            .unwrap(),
    );
    let provider = ToolScript::new(vec![vec![tool_call("c1", "t")]], None);
    let r = cap_rig_with(
        provider,
        vec![tool("t", true, Out::Value(value))],
        None,
        Some(strategies),
    );
    let _ = r.turn("go").await;
    r.tool_message("c1")
}

fn tiny_shapes() -> Vec<(&'static str, Value)> {
    let wide: serde_json::Map<String, Value> = (0..50)
        .map(|k| (format!("f{k:03}"), json!(lines_of(300))))
        .collect();
    vec![
        ("[5K,5K]", json!([lines_of(5_000), lines_of(5_000)])),
        (
            "[5K,5K,5K]",
            json!([lines_of(5_000), lines_of(5_000), lines_of(5_000)]),
        ),
        ("wide 50x300", Value::Object(wide)),
    ]
}

#[tokio::test]
async fn test_threshold_shapes_at_caps_250_300_400_should_stay_valid_json_within_the_cap() {
    for cap in [250u32, 300, 400] {
        for (name, value) in tiny_shapes() {
            let content = run_at(value, cap).await;
            assert!(content.contains(MARKER_START), "{name} @ {cap}: cut");
            let tokens = estimate_text_tokens(&content);
            assert!(tokens <= cap, "{name} @ {cap}: {tokens} tokens");
            serde_json::from_str::<Value>(&content)
                .unwrap_or_else(|e| panic!("{name} @ {cap} is not JSON ({e}): {content}"));
        }
    }
}
