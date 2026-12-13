#![allow(clippy::expect_used, clippy::unwrap_used, clippy::panic)]
//! B5 of `docs/plans/harness-p0-2026-12.md` (P0-B), agent level: with
//! `[context] calibrate_tokens = false` the ratio stays 1.0 and fitting is today's.
//!
//! Interface assumption: `StrategySelection.calibrate_tokens: Chosen<bool>` (hone-config)
//! reaches the agent through `ResolvedStrategies` / `AgentHandle::spawn_with_strategies`.
//! This file fails to compile until that field exists (the contract adds it); the rest of
//! P0-B is in `p0b_token_calibration.rs`.

mod calibration_support;

use std::sync::Arc;

use calibration_support::*;
use hone_config::strategy::{Flags, StrategySelection};
use hone_core::AgentHandle;
use hone_core::strategy::{StrategyDeps, StrategyRegistry};

fn rig(calibrate: bool) -> Rig {
    let mut sel = StrategySelection::from_sources(
        None,
        None,
        &|_: &str| None,
        &Flags {
            no_inject: true,
            ..Default::default()
        },
    )
    .unwrap_or_else(|e| panic!("{e}"));
    sel.calibrate_tokens.value = calibrate;
    let strategies = Arc::new(
        StrategyRegistry::with_builtins()
            .build(&sel, &StrategyDeps::default())
            .unwrap_or_else(|e| panic!("build failed: {e}")),
    );
    let provider = Calib::constant(1.6);
    let h =
        AgentHandle::spawn_with_strategies(agent_config(MODEL, provider.clone()), Some(strategies));
    Rig { h, provider }
}

#[tokio::test]
async fn test_b5_with_calibration_on_the_same_setup_should_learn_the_ratio() {
    // Control for the tests below: same rig, switch on.
    let r = rig(true);
    r.fill_to("a", 3000).await;

    let _ = r.turn("one").await;
    let second = r.turn("two").await;

    assert_close(ratio(&second[0]), 1.6, 0.04, "second call");
}

#[tokio::test]
async fn test_b5_with_calibration_off_the_ratio_should_stay_one() {
    let r = rig(false);
    r.fill_to("a", 3000).await;

    let _ = r.turn("one").await;
    let second = r.turn("two").await;
    let third = r.turn("three").await;

    assert_eq!(ratio(&second[0]), 1.0);
    assert_eq!(ratio(&third[0]), 1.0);
}

#[tokio::test]
async fn test_b5_with_calibration_off_fitting_should_be_unchanged() {
    let r = rig(false);
    r.fill_to("a", 3000).await;
    let _ = r.turn("one").await;
    r.fill_to("b", 50_000).await;

    let _ = r.turn("two").await;

    let sent = r.sent_history_tokens();
    assert!(
        sent >= 49_000,
        "no trimming at 50K of a 64K budget; sent {sent}"
    );
    assert!(!r.emergency_in_last_request());
}
