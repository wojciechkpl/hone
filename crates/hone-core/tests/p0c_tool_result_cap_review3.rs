#![allow(clippy::expect_used, clippy::unwrap_used, clippy::panic)]
//! P0-C final pass (docs/plans/harness-p0-2026-12.md, C2 Object/Array as revised in 01e13af):
//! one-sided arrays get the whole room, markers' N values add up to what was removed, fields
//! larger than an equal share split the room equally, and a wide map's `"…"` field. Cases ported
//! from the reviewer's probes. Setup as in `p0c_tool_result_cap.rs` (cap 16,000 tokens).

mod calibration_support;

use calibration_support::*;
use hone_core::estimate_text_tokens;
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

/// The `N` of every marker in `s`.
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

/// Run `value` through a tool; returns (its tokens before, the message the model got).
async fn run(value: Value) -> (u32, String) {
    let before = estimate_text_tokens(&serde_json::to_string(&value).unwrap());
    let provider = ToolScript::new(vec![vec![tool_call("c1", "t")]], None);
    let r = cap_rig(provider, vec![tool("t", true, Out::Value(value))]);
    let _ = r.turn("go").await;
    (before, r.tool_message("c1"))
}

/// The markers' N values must add up to the tokens really removed (within `tol`).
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

fn kept_tokens(v: &Value, key: &str) -> u32 {
    estimate_text_tokens(v[key].as_str().unwrap_or("")) - 4
}

// ---- A: MCP shape, one-element arrays ------------------------------------------------------------

#[tokio::test]
async fn test_a_an_mcp_result_with_one_text_block_should_use_the_room_and_count_honestly() {
    let (before, content) =
        run(json!({ "content": [{ "type": "text", "text": lines_of(40_000) }], "isError": false }))
            .await;

    let v = parse(&content);
    let tokens = estimate_text_tokens(&content);
    assert!(tokens <= CAP, "{tokens}");
    assert!(
        tokens as f64 >= 0.9 * CAP as f64,
        "a one-element array gets the whole room: {tokens} of {CAP}"
    );
    let blocks = v["content"].as_array().unwrap();
    assert_eq!(
        blocks.len(),
        1,
        "no marker element when no element was dropped"
    );
    assert!(blocks[0].is_object());
    assert_honest_markers(before, &content, 0.10);
}

#[tokio::test]
async fn test_a_an_mcp_result_with_two_text_blocks_should_count_honestly() {
    let (before, content) = run(json!({
        "content": [
            { "type": "text", "text": lines_of(30_000) },
            { "type": "text", "text": lines_of(30_000) },
        ],
        "isError": false
    }))
    .await;

    let v = parse(&content);
    assert!(estimate_text_tokens(&content) <= CAP);
    let blocks = v["content"].as_array().unwrap();
    assert_eq!(
        blocks.len(),
        2,
        "no marker element: both blocks were shrunk, not dropped"
    );
    assert!(blocks.iter().all(Value::is_object));
    assert_honest_markers(before, &content, 0.10);
}

#[tokio::test]
async fn test_a_a_single_element_array_nested_ten_deep_should_use_the_room_and_count_honestly() {
    let mut v = json!(lines_of(100_000));
    for _ in 0..10 {
        v = json!([v]);
    }

    let (before, content) = run(v).await;

    parse(&content);
    let tokens = estimate_text_tokens(&content);
    assert!(tokens <= CAP, "{tokens}");
    assert!(
        tokens as f64 >= 0.8 * CAP as f64,
        "uses the room: {tokens} of {CAP}"
    );
    assert_honest_markers(before, &content, 0.10);
}

// ---- B: no cliff in the share a large field gets -------------------------------------------------

async fn stderr_kept(stderr_tokens: u32) -> u32 {
    let (_, content) = run(json!({
        "stdout": lines_of(200_000),
        "stderr": lines_of(stderr_tokens),
        "exit_code": 1
    }))
    .await;
    let v = parse(&content);
    assert!(estimate_text_tokens(&content) <= CAP);
    assert_eq!(v["exit_code"], 1);
    kept_tokens(&v, "stderr")
}

#[tokio::test]
async fn test_b_a_slightly_larger_stderr_should_not_lose_most_of_what_it_kept() {
    let at_7_9k = stderr_kept(7_900).await;
    let at_8_3k = stderr_kept(8_300).await;

    assert!(
        at_8_3k as f64 >= 0.8 * at_7_9k as f64,
        "kept {at_7_9k} tokens of a 7.9K stderr but only {at_8_3k} of an 8.3K one"
    );
}

#[tokio::test]
async fn test_b_a_20k_stderr_should_keep_a_reasonable_share_of_the_cap() {
    let kept = stderr_kept(20_000).await;

    assert!(
        kept as f64 >= 0.3 * CAP as f64,
        "stderr keeps {kept} tokens, under 30% of the cap"
    );
}

// ---- m1: big fields at the edges of a wide map ----------------------------------------------------

#[tokio::test]
async fn test_m1_a_big_first_field_of_a_wide_map_should_be_kept_shrunk() {
    let big = lines_of(20_000);
    let mut m = serde_json::Map::new();
    m.insert("a/big.rs".into(), json!(big));
    for k in 0..300 {
        m.insert(format!("src/f{k:03}.rs"), json!(lines_of(300)));
    }

    let (_, content) = run(Value::Object(m)).await;

    let v = parse(&content);
    let tokens = estimate_text_tokens(&content);
    assert!(tokens <= CAP, "{tokens}");
    assert!(
        tokens as f64 >= 0.8 * CAP as f64,
        "uses the room: {tokens} of {CAP}"
    );
    let first = v["a/big.rs"].as_str().expect("the first field is present");
    assert!(first.contains(MARKER_START), "shrunk, not whole");
    assert!(first.len() < big.len());
    assert!(
        big.starts_with(
            first
                .split(MARKER_START)
                .next()
                .unwrap()
                .trim_end_matches('\n')
        )
    );
}

#[tokio::test]
async fn test_m1_two_huge_fields_among_many_should_both_be_kept_shrunk() {
    let mut m = serde_json::Map::new();
    m.insert("aaa_huge".into(), json!(lines_of(50_000)));
    m.insert("zzz_huge".into(), json!(lines_of(50_000)));
    for k in 0..200 {
        m.insert(format!("m{k:03}"), json!(lines_of(300)));
    }

    let (_, content) = run(Value::Object(m)).await;

    let v = parse(&content);
    assert!(estimate_text_tokens(&content) <= CAP);
    for key in ["aaa_huge", "zzz_huge"] {
        let kept = v[key]
            .as_str()
            .unwrap_or_else(|| panic!("{key} is present"));
        assert!(kept.contains(MARKER_START), "{key} is shrunk, not whole");
        assert!(
            estimate_text_tokens(kept) > 200,
            "{key} keeps more than a marker: {} tokens",
            estimate_text_tokens(kept)
        );
    }
}

// ---- m2: the "…" field of a wide map ---------------------------------------------------------------

#[tokio::test]
async fn test_m2_a_wide_map_cut_should_end_with_the_ellipsis_field_holding_the_marker() {
    let source: serde_json::Map<String, Value> = (0..500)
        .map(|k| (format!("field_{k:03}"), json!(lines_of(300))))
        .collect();

    let (_, content) = run(Value::Object(source)).await;

    let v = parse(&content);
    let obj = v.as_object().unwrap();
    let marker = obj
        .get("\u{2026}")
        .and_then(Value::as_str)
        .expect("a field with the key \"…\"");
    assert!(marker.contains(MARKER_START), "{marker}");
    assert_eq!(
        obj.keys().last().map(String::as_str),
        Some("\u{2026}"),
        "with sorted keys the marker field comes last"
    );
}
