#![allow(clippy::expect_used, clippy::unwrap_used, clippy::panic)]
//! C5 of `docs/plans/harness-p0-2026-12.md` (P0-C): `ContextReceipt` gains `tool_results_cut: u32`,
//! serde default `0`, so receipts written before P0-C still parse. Observed through serde only
//! (deserialize, re-serialize, read the key), so this compiles against today's API.

use hone_proto::ContextReceipt;
use serde_json::{Value, json};

fn old_receipt_json() -> Value {
    json!({
        "turn": 1, "call": 1, "model": "mock:test",
        "request_sha256": "ab".repeat(32),
        "blocks": [], "dropped": [], "compaction": [], "tools_offered": [],
        "history_len": 0, "history_root": "cd".repeat(32),
    })
}

fn cut_of(r: &ContextReceipt) -> u64 {
    serde_json::to_value(r).unwrap()["tool_results_cut"]
        .as_u64()
        .unwrap_or_else(|| panic!("a serialized receipt has a numeric `tool_results_cut` key"))
}

#[test]
fn test_c5_a_receipt_without_tool_results_cut_should_parse_with_zero() {
    let r: ContextReceipt = serde_json::from_value(old_receipt_json()).expect("parses");

    assert_eq!(cut_of(&r), 0);
}

#[test]
fn test_c5_a_receipt_with_tool_results_cut_should_keep_it_through_a_round_trip() {
    let mut j = old_receipt_json();
    j["tool_results_cut"] = json!(3);

    let r: ContextReceipt = serde_json::from_value(j).expect("parses");
    let back: ContextReceipt = serde_json::from_str(&serde_json::to_string(&r).unwrap()).unwrap();

    assert_eq!(cut_of(&r), 3);
    assert_eq!(back, r);
}
