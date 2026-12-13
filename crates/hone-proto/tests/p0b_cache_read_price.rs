#![allow(clippy::expect_used, clippy::unwrap_used, clippy::panic)]
//! B7 of `docs/plans/harness-p0-2026-12.md` (P0-B): a price entry with no `cache_read_per_million`
//! charges cached tokens at the input rate (it never under-counts); an explicit rate is kept.
//! The same holds for the long-prompt tier's own rates.

use hone_proto::{LongPromptRates, ModelId, PricingEntry};

fn close(a: f64, b: f64) -> bool {
    (a - b).abs() <= 1e-9
}

fn entry(cache_read: Option<f64>) -> PricingEntry {
    PricingEntry {
        model: ModelId::new("test:m"),
        input_per_million: 2.0,
        output_per_million: 8.0,
        cache_read_per_million: cache_read,
        cache_creation_per_million: None,
        long_prompt: None,
    }
}

#[test]
fn test_b7_a_missing_cache_read_price_should_charge_the_input_rate() {
    // Guard first: an explicit rate is used as it is.
    let explicit = entry(Some(0.5)).calculate_cost(1_000, 100, 500, 0);
    assert!(
        close(explicit, (1_000.0 * 2.0 + 100.0 * 8.0 + 500.0 * 0.5) / 1e6),
        "{explicit}"
    );

    let got = entry(None).calculate_cost(1_000, 100, 500, 0);

    assert!(
        close(got, (1_000.0 * 2.0 + 100.0 * 8.0 + 500.0 * 2.0) / 1e6),
        "{got}"
    );
}

#[test]
fn test_b7_a_missing_cache_read_price_in_the_long_prompt_tier_should_charge_the_tiers_input_rate() {
    let mut e = entry(Some(0.5));
    e.long_prompt = Some(LongPromptRates {
        above_prompt_tokens: 100_000,
        input_per_million: 10.0,
        output_per_million: 20.0,
        cache_read_per_million: None,
        cache_creation_per_million: Some(12.5),
    });

    // prompt = 60K + 50K = 110K: the tier applies; cached tokens cost the tier's input rate.
    let got = e.calculate_cost(60_000, 0, 50_000, 0);
    assert!(close(got, (60_000.0 + 50_000.0) * 10.0 / 1e6), "{got}");

    // Below the tier the base rates apply, and the base cache rate is explicit.
    let below = e.calculate_cost(1_000, 0, 500, 0);
    assert!(close(below, (1_000.0 * 2.0 + 500.0 * 0.5) / 1e6), "{below}");
}
