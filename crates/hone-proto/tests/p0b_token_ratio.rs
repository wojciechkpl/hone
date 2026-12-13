#![allow(clippy::expect_used, clippy::unwrap_used, clippy::panic)]
//! B4 of `docs/plans/harness-p0-2026-12.md` (P0-B): `ContextReceipt` gains
//! `token_ratio: f32`, serde default `1.0`, so receipts written before P0-B still parse.
//!
//! Observed through serde only (deserialize, then re-serialize and read the JSON key), so
//! this file compiles against today's API and fails at run time until the field exists.

use hone_proto::ContextReceipt;
use serde_json::{Value, json};

fn old_receipt_json() -> Value {
    json!({
        "turn": 1,
        "call": 1,
        "model": "mock:test",
        "request_sha256": "ab".repeat(32),
        "blocks": [],
        "dropped": [],
        "compaction": [],
        "tools_offered": [],
        "history_len": 0,
        "history_root": "cd".repeat(32),
    })
}

fn ratio_of(r: &ContextReceipt) -> f64 {
    serde_json::to_value(r).unwrap()["token_ratio"]
        .as_f64()
        .unwrap_or_else(|| panic!("a serialized receipt has a numeric `token_ratio` key"))
}

#[test]
fn test_b4_a_receipt_without_token_ratio_should_parse_with_ratio_one() {
    let r: ContextReceipt = serde_json::from_value(old_receipt_json()).expect("old receipt parses");

    assert_eq!(ratio_of(&r), 1.0);
}

#[test]
fn test_b4_a_receipt_with_token_ratio_should_keep_it_through_a_round_trip() {
    let mut j = old_receipt_json();
    j["token_ratio"] = json!(1.5);

    let r: ContextReceipt = serde_json::from_value(j).expect("parses");
    assert_eq!(ratio_of(&r), 1.5);

    let back: ContextReceipt = serde_json::from_str(&serde_json::to_string(&r).unwrap()).unwrap();
    assert_eq!(back, r);
    assert_eq!(ratio_of(&back), 1.5);
}
