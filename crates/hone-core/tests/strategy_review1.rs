#![allow(clippy::expect_used, clippy::unwrap_used, clippy::panic)]
//! Review round 1 of `docs/plans/strategy-registry-spec.md` in `hone-core`:
//! S11 (a project budget_ratio is a cap), S17 (trim-only keeps the phase tracker)
//! and the History half of S21 (receipts name the compactor). No new API: these
//! are behaviour tests. S13, S14 and the writer half of S21 (new API) are in
//! `strategy_review1_api.rs`.

mod receipts_support;

use std::sync::Arc;

use hone_config::resolve::ConfigLayer;
use hone_config::strategy::{Flags, StrategySelection};
use hone_core::strategy::{ResolvedStrategies, StrategyDeps, StrategyRegistry};
use hone_core::Agent;
use hone_proto::{AgentEvent, ContextReceipt, Slot, sha256_hex};
use receipts_support::*;
use serde_json::json;
use tokio::sync::mpsc;

const USER: &str = "/home/u/.config/hone/config.toml";
const PROJECT: &str = "/repo/.hone/config.toml";

fn no_inject() -> Flags {
    Flags {
        no_inject: true,
        ..Default::default()
    }
}

fn resolve(user: Option<&str>, project: Option<&str>) -> Arc<ResolvedStrategies> {
    let u = user.map(|t| ConfigLayer::from_toml(USER, t).unwrap());
    let p = project.map(|t| ConfigLayer::from_toml(PROJECT, t).unwrap());
    resolve_with(u, p, false)
}

/// The S11 tests are about the budget only. They overshoot it with several results each under
/// the P0-C cap, so older results must not be compressed away: they use the trim-only compactor
/// (it still trims and still has the emergency check).
fn resolve_budget(user: Option<&str>, project: Option<&str>) -> Arc<ResolvedStrategies> {
    let u = user.map(|t| ConfigLayer::from_toml(USER, t).unwrap());
    let p = project.map(|t| ConfigLayer::from_toml(PROJECT, t).unwrap());
    resolve_with(u, p, true)
}

fn resolve_with(
    u: Option<ConfigLayer>,
    p: Option<ConfigLayer>,
    trim_only: bool,
) -> Arc<ResolvedStrategies> {
    let mut sel =
        StrategySelection::from_sources(u.as_ref(), p.as_ref(), &|_| None, &no_inject()).unwrap();
    if trim_only {
        sel.compactor.value = "trim-only".to_owned();
    }
    Arc::new(
        StrategyRegistry::with_builtins()
            .build(&sel, &StrategyDeps::default())
            .unwrap_or_else(|e| panic!("build failed: {e}")),
    )
}

async fn run_agent(
    s: Arc<ResolvedStrategies>,
    rounds: Vec<Vec<hone_proto::ToolCallRequest>>,
    prompt: &str,
) -> (Agent, Arc<Script>, Vec<AgentEvent>) {
    let provider = Script::new(rounds);
    let mut agent = Agent::new(config(provider.clone(), Opts::default())).with_strategies(s);
    let (tx, mut rx) = mpsc::channel::<AgentEvent>(4096);
    agent.run_turn(prompt, tx).await.unwrap();
    let mut events = Vec::new();
    while let Ok(e) = rx.try_recv() {
        events.push(e);
    }
    (agent, provider, events)
}

// ---- S11: a project budget_ratio is a cap ---------------------------------------------------------------

/// The stored history's size (`Agent::context_token_count`, which is `min(stored, request budget)`)
/// after 70 results of about 1.5K tokens each: far more than any candidate budget (38.4K, 64K
/// or 76.8K), so the stored history sits at the budget in force, trimmed to it as results arrive.
/// (P0-C caps one result at a quarter of the budget, so one huge read can no longer be used.)
/// The trim-only compactor keeps older results from being compressed away.
async fn stored_after_a_long_read(s: Arc<ResolvedStrategies>) -> u32 {
    let rounds = (0..70)
        .map(|i| {
            vec![call(
                &format!("r{i}"),
                "read_file",
                json!({ "tag": format!("r{i}"), "reps": 300 }),
            )]
        })
        .collect();
    let (agent, _, _) = run_agent(s, rounds, "read it").await;
    agent.context_token_count()
}

/// `stored` sits at `budget`: at most the budget, and within a few K of it (trimming drops whole
/// results). The budgets under test are at least 12K apart, so this leaves about a 10K margin.
fn at_budget(stored: u32, budget: u32) -> bool {
    stored <= budget && stored + 4_000 >= budget
}

#[tokio::test]
async fn test_s11_a_project_ratio_above_the_model_default_should_not_raise_the_budget() {
    let control_default = stored_after_a_long_read(resolve_budget(None, None)).await;
    assert!(
        at_budget(control_default, 64_000),
        "control: the default 0.5 budget is 64K: {control_default}"
    );
    let control_user = stored_after_a_long_read(resolve_budget(
        Some("[context]\nbudget_ratio = 0.6\n"),
        None,
    ))
    .await;
    assert!(
        at_budget(control_user, 76_800),
        "control: a USER 0.6 really raises the budget to 76.8K: {control_user}"
    );

    let project = stored_after_a_long_read(resolve_budget(
        None,
        Some("[context]\nbudget_ratio = 0.6\n"),
    ))
    .await;
    assert!(
        at_budget(project, 64_000),
        "a project 0.6 is a cap: min(0.5, 0.6) = 0.5, the same as no project value: {project}"
    );
}

#[tokio::test]
async fn test_s11_a_project_ratio_below_the_default_should_still_lower_the_budget() {
    let control = stored_after_a_long_read(resolve_budget(None, None)).await;
    assert!(at_budget(control, 64_000), "control: {control}");

    let lowered = stored_after_a_long_read(resolve_budget(
        None,
        Some("[context]\nbudget_ratio = 0.3\n"),
    ))
    .await;

    assert!(
        at_budget(lowered, 38_400),
        "a project file can lower the budget to 0.3 x 128K = 38.4K: {lowered}"
    );
}

#[tokio::test]
async fn test_s11_the_effective_ratio_should_be_the_smaller_of_user_and_project() {
    // user 0.6 + project 0.5: min = 0.5 -> 64K.
    let s = resolve_budget(
        Some("[context]\nbudget_ratio = 0.6\n"),
        Some("[context]\nbudget_ratio = 0.5\n"),
    );
    let both = stored_after_a_long_read(s).await;
    assert!(at_budget(both, 64_000), "{both}");
    // user 0.5 + project 0.6: min = 0.5, the project cannot lift the user's value.
    let s = resolve_budget(
        Some("[context]\nbudget_ratio = 0.5\n"),
        Some("[context]\nbudget_ratio = 0.6\n"),
    );
    let both = stored_after_a_long_read(s).await;
    assert!(at_budget(both, 64_000), "{both}");
}

// ---- S17: trim-only keeps the phase tracker -------------------------------------------------------------------

fn reads_then_edit() -> Vec<Vec<hone_proto::ToolCallRequest>> {
    // r1 is older than the recent window (4 for `mock:test`).
    let mut rounds: Vec<_> = (1..=6).map(|i| vec![read(&format!("r{i}"))]).collect();
    rounds.push(vec![call("e1", "edit_file", json!({ "tag": "e1" }))]);
    rounds
}

fn tool_texts(agent: &Agent) -> Vec<String> {
    agent
        .messages()
        .iter()
        .filter(|m| m.role == hone_proto::Role::Tool)
        .map(|m| m.content.as_text())
        .collect()
}

#[tokio::test]
async fn test_s17_trim_only_should_still_record_phase_transitions() {
    for toml in [
        "[context]\ncompactor = \"trim-only\"\n",
        "[context]\ncompactor = \"trim-only\"\n[context.graduated]\nphase = true\n",
    ] {
        let (agent, _, _) = run_agent(resolve(Some(toml), None), reads_then_edit(), "fix it").await;

        assert_eq!(
            agent.metrics_snapshot().phase_transitions,
            1,
            "the tracker runs under trim-only: {toml:?}"
        );
        assert!(
            tool_texts(&agent)[0].contains("lorem"),
            "...but nothing is compacted: {toml:?}"
        );
    }
}

// ---- S21: receipts name the compactor and the writer ------------------------------------------------------------

fn first_receipt(events: &[AgentEvent]) -> ContextReceipt {
    events
        .iter()
        .find_map(|e| match e {
            AgentEvent::ContextAssembled { receipt } => Some(receipt.clone()),
            _ => None,
        })
        .expect("a receipt")
}

#[tokio::test]
async fn test_s21_the_history_block_should_name_the_compactor_with_the_phase_param() {
    for (toml, name, params) in [
        ("", "graduated", r#"{"phase":false}"#),
        (
            "[context.graduated]\nphase = true\n",
            "graduated",
            r#"{"phase":true}"#,
        ),
        (
            "[context]\ncompactor = \"trim-only\"\n",
            "trim-only",
            r#"{"phase":false}"#,
        ),
    ] {
        let (_, _, events) = run_agent(resolve(Some(toml), None), vec![], "hello").await;

        let receipt = first_receipt(&events);
        let history = receipt
            .blocks
            .iter()
            .find(|b| b.slot == Slot::History)
            .expect("a History block");
        assert_eq!(history.strategy.name, name, "{toml:?}");
        assert_eq!(
            history.strategy.params_sha256,
            sha256_hex(params.as_bytes()),
            "{toml:?}: params {params}"
        );
    }
}

#[tokio::test]
async fn test_s21_trim_only_should_report_phase_off_whatever_the_phase_setting() {
    // trim-only never runs phase compaction, so the receipt must not claim it does.
    let toml = "[context]\ncompactor = \"trim-only\"\n[context.graduated]\nphase = true\n";
    let (_, _, events) = run_agent(resolve(Some(toml), None), vec![], "hello").await;

    let receipt = first_receipt(&events);
    let history = receipt
        .blocks
        .iter()
        .find(|b| b.slot == Slot::History)
        .expect("a History block");
    assert_eq!(history.strategy.name, "trim-only");
    assert_eq!(
        history.strategy.params_sha256,
        sha256_hex(br#"{"phase":false}"#),
        "trim-only with phase = true still reports {{\"phase\":false}}"
    );
}
