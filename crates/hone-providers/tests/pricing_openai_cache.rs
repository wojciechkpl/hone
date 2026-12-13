#![allow(clippy::expect_used, clippy::unwrap_used, clippy::panic)]
//! B7 of `docs/plans/harness-p0-2026-12.md` (P0-B): the shipped table prices OpenAI's cached input.
//! gpt-4o: $2.50 input, $1.25 cached input, $10 output per million; gpt-4o-mini: $0.15, $0.075, $0.60.
//! Usage follows the one convention: `input` excludes the cached tokens.

use hone_proto::ModelId;
use hone_providers::PricingTable;

fn cost(model: &str, input: u32, output: u32, cache_read: u32) -> f64 {
    PricingTable::default_table()
        .get(&ModelId::new(model))
        .unwrap_or_else(|| panic!("{model} is in the shipped table"))
        .calculate_cost(input, output, cache_read, 0)
}

#[test]
fn test_b7_gpt_4o_should_charge_cached_tokens_at_the_cached_input_rate() {
    let got = cost("openai:gpt-4o", 476, 1_000, 1_024);

    let want = (476.0 * 2.50 + 1_024.0 * 1.25 + 1_000.0 * 10.0) / 1e6;
    assert!((got - want).abs() < 1e-12, "got {got}, want {want}");
}

#[test]
fn test_b7_gpt_4o_mini_should_charge_cached_tokens_at_the_cached_input_rate() {
    let got = cost("openai:gpt-4o-mini", 476, 1_000, 1_024);

    let want = (476.0 * 0.15 + 1_024.0 * 0.075 + 1_000.0 * 0.60) / 1e6;
    assert!((got - want).abs() < 1e-12, "got {got}, want {want}");
}
