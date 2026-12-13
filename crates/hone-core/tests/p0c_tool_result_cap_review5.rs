#![allow(clippy::expect_used, clippy::unwrap_used, clippy::panic)]
//! P0-C (docs/plans/harness-p0-2026-12.md, C2 as changed in 1616e88): each element is shrunk at
//! most once per level (deep chains stay fast), and N counts the dropped slice. Cap 16,000 tokens.

mod calibration_support;

use std::time::Instant;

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

/// Run, then check: finished within `secs`, valid JSON, within the cap.
async fn timed(name: &str, v: Value, secs: f64) {
    let t = Instant::now();
    let (_, content) = run(v).await;
    let took = t.elapsed().as_secs_f64();
    assert!(took < secs, "{name}: took {took:.1} s, limit {secs} s");
    parse(&content);
    let tokens = estimate_text_tokens(&content);
    assert!(tokens <= CAP, "{name}: {tokens} tokens over the cap");
}

#[tokio::test]
async fn test_deep_a_12_deep_single_element_array_chain_should_finish_in_under_5_seconds() {
    let mut v = json!(lines_of(20_000));
    for _ in 0..12 {
        v = json!([v]);
    }
    timed("12-deep [v] chain, 20K leaf", v, 5.0).await;
}

#[tokio::test]
async fn test_deep_8_levels_of_element_and_small_footer_should_finish_in_under_5_seconds() {
    let mut v = json!(lines_of(20_000));
    for _ in 0..8 {
        v = json!([v, "footer"]);
    }
    timed("8-deep [v, footer] chain, 20K leaf", v, 5.0).await;
}

#[tokio::test]
async fn test_deep_8_levels_of_object_with_array_should_finish_in_under_5_seconds() {
    let mut v = json!(lines_of(20_000));
    for _ in 0..8 {
        v = json!({ "x": [v] });
    }
    timed("8-deep {x:[v]} chain, 20K leaf", v, 5.0).await;
}

async fn assert_n_from_dropped_slice(v: Value) {
    let (before, content) = run(v).await;
    parse(&content);
    assert!(estimate_text_tokens(&content) <= CAP);
    assert_honest_markers(before, &content, 0.10);
}

#[tokio::test]
async fn test_n_30000_short_words_should_count_the_dropped_slice_honestly() {
    let words = ["the", "a", "of", "to", "is"];
    let v: Vec<&str> = (0..30_000).map(|i| words[i % 5]).collect();
    assert_n_from_dropped_slice(json!(v)).await;
}

#[tokio::test]
async fn test_n_60000_single_character_strings_should_count_the_dropped_slice_honestly() {
    let v: Vec<String> = (0..60_000)
        .map(|i| ((b'a' + (i % 26) as u8) as char).to_string())
        .collect();
    assert_n_from_dropped_slice(json!(v)).await;
}
