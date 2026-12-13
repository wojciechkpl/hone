#![allow(clippy::expect_used, clippy::unwrap_used, clippy::panic)]
//! C1/C4 of `docs/plans/harness-p0-2026-12.md` (P0-C), agent level: `[context] tool_result_max_share`
//! reaches the agent through `StrategySelection.tool_result_max_share: Chosen<f32>` ->
//! `ResolvedStrategies` -> `AgentHandle::spawn_with_strategies`. With share 0.1 the cap on the
//! 64,000-token request budget is 6,400 tokens.
//!
//! Fails to compile until the new selection field exists (the contract adds it); the rest of
//! P0-C is in `p0c_tool_result_cap.rs`.

mod calibration_support;

use std::sync::Arc;

use calibration_support::*;
use hone_config::strategy::{Flags, StrategySelection};
use hone_core::estimate_text_tokens;
use hone_core::strategy::{StrategyDeps, StrategyRegistry};
use serde_json::json;

fn rig(share: f32, source: &str) -> CapRig {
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
    sel.tool_result_max_share.value = share;
    let strategies = Arc::new(
        StrategyRegistry::with_builtins()
            .build(&sel, &StrategyDeps::default())
            .unwrap_or_else(|e| panic!("build failed: {e}")),
    );
    let provider = ToolScript::new(vec![vec![tool_call("c1", "par_tool")]], None);
    cap_rig_with(
        provider,
        vec![tool("par_tool", true, Out::Value(json!(source)))],
        None,
        Some(strategies),
    )
}

#[tokio::test]
async fn test_c4_a_lower_share_should_lower_the_cap_and_the_percentage_in_the_marker() {
    let source = lines_of(10_000);

    let r = rig(0.1, &source);
    let _ = r.turn("go").await;
    let seen = visible(&r.tool_message("c1"));

    let cut = split_at_marker(&seen, "10").expect("10K tokens is over a 6.4K cap");
    let head = estimate_text_tokens(&cut.head) as f64;
    assert!(
        (0.62 * 6_400.0..=0.72 * 6_400.0).contains(&head),
        "head {head}"
    );
    assert!(estimate_text_tokens(&seen) <= 6_400 + 300);

    // Control: the default share (0.25, cap 16K) leaves the same result alone.
    let default = rig(0.25, &source);
    let _ = default.turn("go").await;
    assert!(split_at_marker(&visible(&default.tool_message("c1")), "25").is_none());
}
