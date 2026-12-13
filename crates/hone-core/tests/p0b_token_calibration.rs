#![allow(clippy::expect_used, clippy::unwrap_used, clippy::panic)]
//! P0-B of `docs/plans/harness-p0-2026-12.md`: token counts calibrated to the model.
//!
//! The scripted provider reports a prompt size of `ratio x` Hone's own estimate of the
//! request it got (see `calibration_support`). Everything is observed through public
//! behaviour: the receipts' `token_ratio` (read from the receipt JSON, so this file
//! compiles today), and what the provider receives.
//!
//! Setup facts: model `mock:test` is unknown, so its history budget is 128K x 0.50 =
//! 64,000 tokens, the emergency ceiling is 95% of that (60,800), and a request is fitted to
//! 64,000 / ratio. Run with `HONE_CONTEXT_WINDOW` unset.
//!
//! - B1: ratio learned, 1.0 on the first call, ~1.6 after; never lowered; clamped to
//!   [1.0, 2.0].
//! - B2: no update when the estimate is under 512, when reported tokens are 0 or absent,
//!   or when the provider runs its own tools.
//! - B3: fitting and the 95% emergency check use `estimated x ratio`.
//! - B4 (receipt field), B5 (off switch), B6 (per model) as named.
//!
//! Assumption: the ratio Hone learns from a call equals `reported / its estimate of that
//! request` within a few percent (the provider here uses the same cl100k per-message sum).

mod calibration_support;

use calibration_support::*;
use hone_proto::{ModelId, TokenUsage};

const TOL: f64 = 0.04;

// ---- B1 / B4: learned, visible in the receipt ------------------------------------------

#[tokio::test]
async fn test_b1_ratio_should_be_one_on_the_first_call_and_the_reported_ratio_after() {
    let r = spawn(Calib::constant(1.6));
    r.fill_to("a", 3000).await;

    let first = r.turn("one").await;
    let second = r.turn("two").await;

    assert_eq!(ratio(&first[0]), 1.0);
    assert_close(ratio(&second[0]), 1.6, TOL, "second call");
}

#[tokio::test]
async fn test_b1_a_smaller_later_ratio_should_not_lower_it() {
    let r = spawn(Calib::sequence(vec![1.6, 1.2, 1.1]));
    r.fill_to("a", 3000).await;

    let _ = r.turn("one").await;
    let second = r.turn("two").await;
    let third = r.turn("three").await;

    assert_close(ratio(&second[0]), 1.6, TOL, "after 1.6");
    assert_close(ratio(&third[0]), 1.6, TOL, "after 1.6 then 1.2");
}

#[tokio::test]
async fn test_b1_a_larger_later_ratio_should_raise_it() {
    let r = spawn(Calib::sequence(vec![1.2, 1.7]));
    r.fill_to("a", 3000).await;

    let _ = r.turn("one").await;
    let second = r.turn("two").await;
    let third = r.turn("three").await;

    assert_close(ratio(&second[0]), 1.2, TOL, "after 1.2");
    assert_close(ratio(&third[0]), 1.7, TOL, "after 1.7");
}

#[tokio::test]
async fn test_b1_a_reported_ratio_of_five_should_be_clamped_to_two() {
    let r = spawn(Calib::constant(5.0));
    r.fill_to("a", 3000).await;

    let _ = r.turn("one").await;
    let second = r.turn("two").await;

    assert_close(ratio(&second[0]), 2.0, 0.005, "clamped");
}

#[tokio::test]
async fn test_b1_a_reported_ratio_below_one_should_leave_it_at_one() {
    let r = spawn(Calib::constant(0.7));
    r.fill_to("a", 3000).await;

    let _ = r.turn("one").await;
    let second = r.turn("two").await;
    let third = r.turn("three").await;

    assert_eq!(ratio(&second[0]), 1.0);
    assert_eq!(ratio(&third[0]), 1.0);
}

// ---- B2: skipped observations ------------------------------------------------------------

#[tokio::test]
async fn test_b2_an_estimate_under_512_tokens_should_not_update_the_ratio() {
    let r = spawn(Calib::constant(1.6));

    let mut seen = vec![];
    for q in ["one", "two", "three"] {
        seen.extend(r.turn(q).await);
    }

    assert!(seen.len() >= 3);
    for rec in &seen {
        assert_eq!(ratio(rec), 1.0, "tiny requests teach nothing");
    }
}

#[tokio::test]
async fn test_b2_zero_or_absent_reported_tokens_should_not_update_the_ratio() {
    let cases: Vec<(&str, Script)> = vec![
        ("no usage event", Box::new(|_, _| Report::Nothing)),
        (
            "all-zero usage",
            Box::new(|_, _| Report::Exact(TokenUsage::default())),
        ),
        (
            "output only",
            Box::new(|_, _| {
                Report::Exact(TokenUsage {
                    output: 50,
                    ..Default::default()
                })
            }),
        ),
    ];
    for (name, script) in cases {
        let r = spawn(Calib::new(script));
        r.fill_to("a", 3000).await;

        let _ = r.turn("one").await;
        let second = r.turn("two").await;

        assert_eq!(ratio(&second[0]), 1.0, "{name}");
    }
}

#[tokio::test]
async fn test_b2_a_provider_that_runs_its_own_tools_should_not_update_the_ratio() {
    let r = spawn(Calib::runs_own_tools(1.6));
    r.fill_to("a", 3000).await;

    let _ = r.turn("one").await;
    let second = r.turn("two").await;

    assert_eq!(ratio(&second[0]), 1.0);
}

#[tokio::test]
async fn test_b2_reported_tokens_should_count_cache_reads_and_writes_too() {
    // reported = input + cache_read + cache_write: split 1.6x over the three fields.
    let script: Script = Box::new(|_, req| {
        let total = (estimate(&req.messages) as f32 * 1.6).ceil() as u32;
        Report::Exact(TokenUsage {
            input: total / 4,
            cache_read: total / 2,
            cache_creation: total - total / 4 - total / 2,
            output: 5,
        })
    });
    let r = spawn(Calib::new(script));
    r.fill_to("a", 3000).await;

    let _ = r.turn("one").await;
    let second = r.turn("two").await;

    assert_close(ratio(&second[0]), 1.6, TOL, "second call");
}

// ---- B3: fitting and the emergency check use estimated x ratio ----------------------------

#[tokio::test]
async fn test_b3_a_request_that_fits_by_the_estimate_should_be_trimmed_once_calibrated() {
    // Control: on the first call the ratio is 1.0 and the same history is sent whole.
    let fresh = spawn(Calib::constant(1.6));
    fresh.fill_to("b", 50_000).await;
    let _ = fresh.turn("first call").await;
    assert!(fresh.sent_history_tokens() >= 49_000);

    // 50K estimated tokens: under the 64K budget as counted, over it as 50K x 1.6 = 80K.
    let r = spawn(Calib::constant(1.6));
    r.fill_to("a", 3000).await;
    let _ = r.turn("one").await;
    r.fill_to("b", 50_000).await;

    let _ = r.turn("two").await;

    let sent = r.sent_history_tokens();
    assert!(sent <= 41_000, "fitted to 64K/1.6 = 40K, sent {sent}");
    assert!(sent >= 25_000, "over-trimmed: {sent}");
}

#[tokio::test]
async fn test_b3_the_emergency_check_should_use_the_calibrated_size() {
    // Control: on the first call the same history does not trigger the emergency.
    let fresh = spawn(Calib::constant(1.6));
    fresh.fill_to("b", 39_000).await;
    let _ = fresh.turn("first call").await;
    assert!(!fresh.emergency_in_last_request());

    // 39K estimated: under 95% of 64K (60.8K) and under the 40K fitting limit, but
    // 39K x 1.6 = 62.4K is over 60.8K.
    let r = spawn(Calib::constant(1.6));
    r.fill_to("a", 3000).await;
    let _ = r.turn("one").await;
    r.fill_to("b", 39_000).await;

    let _ = r.turn("two").await;

    assert!(
        r.emergency_in_last_request(),
        "the summarise-now message should have been added"
    );
    assert!(r.sent_history_tokens() >= 37_000, "not trimmed by fitting");
}

// ---- B6: per-model ratios ----------------------------------------------------------------

fn per_model_script() -> Script {
    Box::new(|_, req| {
        if req.model.as_str() == "mock:a" {
            Report::Ratio(1.6)
        } else {
            Report::Ratio(1.3)
        }
    })
}

#[tokio::test]
async fn test_b6_a_model_switch_should_start_the_new_model_at_one_and_keep_the_old_ratio() {
    let provider = Calib::new(per_model_script());
    let h = hone_core::AgentHandle::spawn(agent_config("mock:a", provider.clone()));
    let r = Rig { h, provider };
    r.fill_to("a", 3000).await;

    let on_a = r.turn("one").await;
    r.h.set_model(ModelId::new("mock:b")).await;
    let first_on_b = r.turn("two").await;
    let second_on_b = r.turn("three").await;
    r.h.set_model(ModelId::new("mock:a")).await;
    let back_on_a = r.turn("four").await;

    assert_eq!(ratio(&on_a[0]), 1.0);
    assert_eq!(first_on_b[0]["model"], "mock:b");
    assert_eq!(
        ratio(&first_on_b[0]),
        1.0,
        "b has its own ratio, starting at 1.0"
    );
    assert_close(ratio(&second_on_b[0]), 1.3, TOL, "b after its first call");
    assert_eq!(back_on_a[0]["model"], "mock:a");
    assert_close(ratio(&back_on_a[0]), 1.6, TOL, "a's ratio is kept");
}

#[tokio::test]
async fn test_b6_usage_reported_by_a_fallback_model_should_not_change_the_requested_models_ratio() {
    let r = spawn(Calib::new(Box::new(|_, _| Report::FallbackRatio {
        fallback: "mock:fb",
        ratio: 1.6,
    })));
    r.fill_to("a", 3000).await;

    let _ = r.turn("one").await;
    let second = r.turn("two").await;

    assert_eq!(second[0]["model"], "mock:test");
    assert_eq!(ratio(&second[0]), 1.0, "the 1.6 belongs to mock:fb");
}
