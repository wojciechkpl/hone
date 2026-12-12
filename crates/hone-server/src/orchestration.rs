//! `POST /orchestrate` — multi-agent orchestrated execution endpoint with
//! SSE streaming.
//!
//! Sibling to `/run`. Where `/run` invokes a single Agent against the user's
//! prompt, `/orchestrate` invokes the [`Orchestrator`] which:
//!
//! 1. Decomposes the prompt into a `TaskPlan` (emits `PlanCreated`)
//! 2. Spawns worker agents per subtask (emits `WorkerStarted` /
//!    `WorkerCompleted`)
//! 3. Tracks budget across the run (emits `BudgetProgress`)
//! 4. Merges all worker results into a final response
//!
//! All four extra event variants flow through the same `mpsc::Sender<AgentEvent>`
//! the rest of the server uses, so the SSE wire format is identical to `/run`.
//!
//! The frontend uses `PlanCreated` to seed a task-tree sidebar and then
//! flips node statuses on `WorkerStarted`/`WorkerCompleted`.

use std::convert::Infallible;
use std::sync::Arc;

use axum::Json;
use axum::extract::{Query, State};
use axum::http::StatusCode;
use axum::response::IntoResponse;
use axum::response::sse::{Event, KeepAlive, Sse};
use futures::stream;
use hone_core::agent_registry::AgentRegistry;
use hone_core::orchestrator::Orchestrator;
use hone_core::{AgentConfig, AgentMode, RetryConfig, SkeletonStrategy};
use hone_proto::{AgentEvent, ModelId, PricingEntry, ToolApprovalPolicy};
use hone_providers::{AnthropicProvider, ModelProvider, PricingTable};
use hone_tools::{
    EditFileTool, GlobTool, GrepTool, ReadFileTool, ShellTool, ToolRegistry, WriteFileTool,
};
use serde::Deserialize;
use tokio::sync::mpsc;

use crate::execution::{HistoryMessage, build_sandbox};
use crate::provenance_writer::{ProvenanceTee, append_user_prompt, open_session_log};
use crate::state::AppState;

/// Default lead-agent system prompt for orchestrated runs. Distinct from
/// `/run`'s prompt because the lead agent's job is *decomposition*, not
/// direct task execution.
const ORCHESTRATOR_SYSTEM_PROMPT: &str = "You are Hone's orchestrator. \
    Decompose the user's request into a small number of focused subtasks, \
    each one assigned to a specialist worker agent.";

/// Default cap on parallel worker agents. Operators can override per-request
/// via `max_workers`.
const DEFAULT_MAX_WORKERS: usize = 4;

/// Request body for `POST /orchestrate`.
#[derive(Debug, Deserialize)]
pub struct OrchestrateRequest {
    pub prompt: String,
    /// Model ID (default: `anthropic:claude-sonnet-4-6`). An id without a
    /// `provider:` prefix is an Anthropic id and gets `anthropic:` added.
    #[serde(default)]
    pub model: Option<String>,
    #[serde(default)]
    pub history: Vec<HistoryMessage>,
    #[serde(default)]
    pub working_dir: Option<String>,
    /// Maximum number of worker subtasks the lead agent is allowed to create
    /// (and therefore the upper bound on parallelism). Defaults to
    /// [`DEFAULT_MAX_WORKERS`].
    #[serde(default)]
    pub max_workers: Option<usize>,
    /// Total cost ceiling across all workers. When exceeded, remaining
    /// workers are short-circuited with a `BudgetExceeded` status.
    #[serde(default)]
    pub total_budget_usd: Option<f64>,
    /// Step mode, with the same rules as `/run`: when `approval_policy` is
    /// given and is not `Auto`, `request_id` is required and the run is
    /// registered under it, so `POST /run/{request_id}/step` answers its
    /// approval prompts. Both are ignored by `?dry_run=true`.
    #[serde(default)]
    pub request_id: Option<String>,
    /// Approval policy of the run's workers. Absent or `Auto`: no step mode.
    #[serde(default)]
    pub approval_policy: Option<ToolApprovalPolicy>,
}

/// Query parameters for `POST /orchestrate`.
#[derive(Debug, Default, Deserialize)]
pub struct DryRunQuery {
    /// When `true`, the handler decomposes the prompt into a plan and returns
    /// it without executing any worker agents.  Defaults to `false`.
    #[serde(default)]
    pub dry_run: bool,
}

/// Resolve an optional `working_dir` against the configured `workspace_root`.
/// Wider mirror of `execution::resolve_working_dir`; we duplicate for now to
/// avoid making that fn `pub`.
fn resolve_working_dir(
    requested: Option<&str>,
    workspace_root: &std::path::Path,
) -> Result<std::path::PathBuf, (StatusCode, String)> {
    let requested = match requested {
        Some(p) if !p.is_empty() => std::path::PathBuf::from(p),
        _ => return Ok(workspace_root.to_path_buf()),
    };
    let canonical = requested.canonicalize().map_err(|e| {
        (
            StatusCode::BAD_REQUEST,
            format!("working_dir does not resolve: {e}"),
        )
    })?;
    if !canonical.starts_with(workspace_root) {
        return Err((
            StatusCode::BAD_REQUEST,
            "working_dir escapes the configured workspace root".to_string(),
        ));
    }
    Ok(canonical)
}

fn make_sse_event(event: AgentEvent, id: u64) -> Event {
    let ev_type = match &event {
        AgentEvent::Token { .. } => "token",
        AgentEvent::ToolCallStart { .. } => "tool_call_start",
        AgentEvent::ToolCallEnd { .. } => "tool_call_end",
        AgentEvent::Done { .. } => "done",
        AgentEvent::Error { .. } => "error",
        AgentEvent::ApprovalRequired { .. } => "approval_required",
        AgentEvent::PlanCreated { .. } => "plan_created",
        AgentEvent::WorkerStarted { .. } => "worker_started",
        AgentEvent::WorkerCompleted { .. } => "worker_completed",
        AgentEvent::BudgetProgress { .. } => "budget_progress",
        AgentEvent::ModelInfo { .. } => "model_info",
        AgentEvent::ToolCallPaused { .. } => "tool_call_paused",
        AgentEvent::ContextInjected { .. } => "context_injected",
        AgentEvent::ContextAssembled { .. } => "context_assembled",
        AgentEvent::MemoryWritten { .. } => "memory_written",
        AgentEvent::MemoryRecalled { .. } => "memory_recalled",
        AgentEvent::ModelFallback { .. } => "model_fallback",
        AgentEvent::UnpricedModel { .. } => "unpriced_model",
        _ => "unknown",
    };
    let data = serde_json::to_string(&event).unwrap_or_else(|_| "{}".to_owned());
    Event::default()
        .event(ev_type)
        .data(data)
        .id(id.to_string())
}

fn build_lead_agent_config(
    provider: Arc<dyn ModelProvider>,
    model_id: ModelId,
    working_dir: std::path::PathBuf,
    policy: Option<hone_tools::policy_gate::PolicyConfig>,
) -> AgentConfig {
    let tools = ToolRegistry::builder()
        .register(Box::new(ReadFileTool))
        .register(Box::new(WriteFileTool))
        .register(Box::new(EditFileTool))
        .register(Box::new(GlobTool))
        .register(Box::new(GrepTool))
        .register(Box::new(ShellTool))
        .build();

    AgentConfig {
        provider,
        tools,
        sandbox: build_sandbox(),
        sandbox_policy: Arc::new(hone_sandbox::SandboxPolicy::permissive()),
        system_prompt: ORCHESTRATOR_SYSTEM_PROMPT.to_string(),
        model: model_id.clone(),
        max_tokens: None,
        temperature: None,
        budget_limit: None,
        pricing: {
            let table = PricingTable::default_table();
            table.get(&model_id).cloned().unwrap_or(PricingEntry {
                model: model_id,
                input_per_million: 0.0,
                output_per_million: 0.0,
                cache_read_per_million: None,
                cache_creation_per_million: None,
                long_prompt: None,
            })
        },
        working_dir,
        memory_store: None,
        retry_config: RetryConfig::default(),
        index: None,
        inject_context: false,
        skeleton_strategy: SkeletonStrategy::default(),
        egress_log: None,
        approval_policy: ToolApprovalPolicy::Auto,
        step_rx: None,
        hooks: None,
        skills: None,
        embedder: None,
        mode: AgentMode::Plan,
        policy,
    }
}

/// `POST /orchestrate` — multi-agent orchestrated execution.
pub async fn orchestrate_handler(
    State(state): State<AppState>,
    Query(dry_run_flag): Query<DryRunQuery>,
    Json(req): Json<OrchestrateRequest>,
) -> Result<axum::response::Response, (StatusCode, String)> {
    // A dry run ignores the step-mode fields; otherwise check the id before it
    // is used anywhere.
    if !dry_run_flag.dry_run {
        crate::execution::validate_request_id(req.request_id.as_deref())?;
    }
    let model_id = crate::execution::run_model_id(req.model.as_deref())?;
    if req.max_workers == Some(0) {
        return Err((
            StatusCode::BAD_REQUEST,
            "max_workers must be at least 1".to_owned(),
        ));
    }
    let working_dir = resolve_working_dir(req.working_dir.as_deref(), &state.workspace_root)?;

    let provider: Option<Arc<dyn ModelProvider>> = state.mock_provider.clone().or_else(|| {
        state
            .provider_key
            .clone()
            .map(|key| -> Arc<dyn ModelProvider> { Arc::new(AnthropicProvider::new(key)) })
    });

    let model_id_str = model_id.as_str().to_owned();

    // ---- Provenance tee --------------------------------------
    //
    // Same shape as `execution::run_handler`, but the session id is always a
    // fresh UUID (the step-mode `request_id` is not reused here).
    let provenance_tee: Option<ProvenanceTee> = if let Some(dir) = state.provenance_dir.clone() {
        let session_id = uuid::Uuid::now_v7().to_string();
        match open_session_log(&dir, &session_id) {
            Ok(mut log) => {
                if let Err(e) = append_user_prompt(&mut log, &req.prompt) {
                    tracing::warn!("provenance: failed to append user prompt: {e}");
                }
                let log = std::sync::Arc::new(tokio::sync::Mutex::new(log));
                Some(ProvenanceTee::new(log, model_id_str.clone()))
            }
            Err(e) => {
                tracing::warn!(
                    "provenance: failed to open session log under {}: {e}",
                    dir.display()
                );
                None
            }
        }
    } else {
        None
    };

    let (tx, rx) = mpsc::channel::<AgentEvent>(256);

    match provider {
        None => {
            let _ = tx.try_send(AgentEvent::Error {
                message: "ANTHROPIC_API_KEY is not configured on this server.".to_string(),
            });
        }
        Some(provider) => {
            let max_workers = req.max_workers.unwrap_or(DEFAULT_MAX_WORKERS);
            let total_budget = req.total_budget_usd;
            let prompt = req.prompt;

            let policy = crate::execution::load_run_policy(&state, &working_dir, None, &*provider)
                .map_err(|msg| (StatusCode::BAD_REQUEST, msg))?;
            let mut lead_config =
                build_lead_agent_config(provider, model_id, working_dir.clone(), policy);

            let is_dry_run = dry_run_flag.dry_run;

            // Step mode (as `/run`): workers get their agent's tools in `Build`
            // mode under the requested approval policy, and ask through the
            // run's step channel. A dry run ignores both fields and registers
            // nothing. Without step mode the config stays Plan/Auto (read-only
            // workers, no prompts).
            let mut run_guard = None;
            if !is_dry_run {
                let (approval_policy, step_rx, guard) = crate::execution::register_step_run(
                    &state,
                    req.request_id.as_deref(),
                    req.approval_policy.as_ref(),
                )?;
                if step_rx.is_some() {
                    lead_config.mode = AgentMode::Build;
                    lead_config.approval_policy = approval_policy;
                    lead_config.step_rx = step_rx;
                }
                run_guard = guard;
            }
            let step_mode = run_guard.is_some();

            // The agent registry is loaded hierarchically (built-ins, user-level,
            // project-level overrides). For an unknown working_dir this falls
            // back to built-ins only.
            let registry = AgentRegistry::load_hierarchical(&working_dir);

            tokio::spawn(async move {
                // Held for the whole run: dropping it frees the request id.
                let _run_guard = run_guard;
                let mut orchestrator = Orchestrator::new(lead_config, registry, max_workers);
                if step_mode {
                    // A person answers the prompts; a client that hangs up
                    // cancels the run.
                    orchestrator = orchestrator.without_worker_timeout();
                }
                if let Some(b) = total_budget {
                    orchestrator = orchestrator.with_total_budget(b);
                }

                if is_dry_run {
                    // Decompose only — do not execute workers.
                    //
                    // We use a private channel so that the agent's internal
                    // `Done` event (emitted by `run_turn`) does not reach the
                    // SSE stream.  Only the orchestration-level events we
                    // construct below are forwarded to `tx`.
                    let (decompose_tx, mut decompose_rx) = mpsc::channel::<AgentEvent>(256);

                    // Forward all events from the decompose turn to `tx`
                    // EXCEPT the terminal `Done` — we will send our own.
                    let tx_fwd = tx.clone();
                    tokio::spawn(async move {
                        while let Some(ev) = decompose_rx.recv().await {
                            match ev {
                                AgentEvent::Done { .. } => {
                                    // Suppress the agent-internal Done; the
                                    // outer dry-run path sends its own Done.
                                }
                                other => {
                                    let _ = tx_fwd.send(other).await;
                                }
                            }
                        }
                    });

                    match orchestrator.decompose(&prompt, decompose_tx).await {
                        Err(err) => {
                            let _ = tx
                                .send(AgentEvent::Error {
                                    message: format!("orchestrator error: {err}"),
                                })
                                .await;
                        }
                        Ok((plan, lead_cost, lead_usage)) => {
                            let subtask_count = plan.subtasks.len();
                            let budget_usd = lead_cost
                                + subtask_count as f64 * hone_core::DEFAULT_WORKER_COST_USD;

                            let _ = tx
                                .send(AgentEvent::PlanCreated {
                                    goal: plan.goal.clone(),
                                    subtask_count,
                                })
                                .await;
                            let _ = tx
                                .send(AgentEvent::BudgetProgress {
                                    spent_usd: lead_cost,
                                    budget_usd: Some(budget_usd),
                                    workers_completed: 0,
                                    workers_total: subtask_count,
                                })
                                .await;
                            let plan_value =
                                serde_json::to_value(&plan).unwrap_or(serde_json::Value::Null);
                            let _ = tx
                                .send(AgentEvent::Done {
                                    usage: lead_usage,
                                    cost_usd: lead_cost,
                                    plan: Some(plan_value),
                                })
                                .await;
                        }
                    }
                } else if let Err(err) = orchestrator.run(&prompt, tx.clone()).await {
                    let _ = tx
                        .send(AgentEvent::Error {
                            message: format!("orchestrator error: {err}"),
                        })
                        .await;
                }
            });
        }
    }

    let mut event_id = 0u64;
    let sse_stream = stream::unfold((rx, provenance_tee), move |(mut rx, mut tee)| async move {
        match rx.recv().await {
            Some(event) => {
                if let Some(t) = tee.as_mut() {
                    t.observe(&event).await;
                }
                event_id += 1;
                let sse = make_sse_event(event, event_id);
                Some((Ok::<Event, Infallible>(sse), (rx, tee)))
            }
            None => None,
        }
    });

    Ok(Sse::new(sse_stream)
        .keep_alive(KeepAlive::default())
        .into_response())
}

#[cfg(test)]
#[allow(clippy::expect_used, clippy::unwrap_used, clippy::panic)]
mod tests {
    use super::*;

    // N11 of docs/plans/fallback-notice-spec.md: a model fallback has its own SSE name
    // (read from the frame's Debug output: the `event:` line is not otherwise reachable).
    #[test]
    fn n11_make_sse_event_names_a_model_fallback() {
        let ev = AgentEvent::ModelFallback {
            requested: "anthropic:claude-x".into(),
            fallback: "openai:gpt-4o".into(),
            reason: "overloaded".into(),
        };
        let frame = format!("{:?}", make_sse_event(ev, 3));
        assert!(frame.contains("event: model_fallback"), "{frame}");
        assert!(!frame.contains("event: unknown"), "{frame}");
    }

    #[test]
    fn make_sse_event_serialises_plan_created() {
        let ev = AgentEvent::PlanCreated {
            goal: "demo".into(),
            subtask_count: 3,
        };
        // We can't easily inspect the SSE Event's body via public API, but
        // we can at least verify construction does not panic and the JSON
        // serialisation we depend on works.
        let _ = make_sse_event(ev.clone(), 1);
        let json = serde_json::to_string(&ev).expect("serialises");
        assert!(json.contains("plan_created"));
        assert!(json.contains("\"goal\":\"demo\""));
    }

    #[test]
    fn make_sse_event_serialises_worker_started() {
        let ev = AgentEvent::WorkerStarted {
            task_id: "t1".into(),
            agent: "researcher".into(),
            description: "look it up".into(),
        };
        let _ = make_sse_event(ev.clone(), 2);
        let json = serde_json::to_string(&ev).expect("ser");
        assert!(json.contains("worker_started"));
        assert!(json.contains("\"task_id\":\"t1\""));
    }

    #[test]
    fn make_sse_event_serialises_worker_completed() {
        let ev = AgentEvent::WorkerCompleted {
            task_id: "t1".into(),
            agent: "researcher".into(),
            status: "completed".into(),
            cost_usd: 0.01,
        };
        let _ = make_sse_event(ev.clone(), 3);
        let json = serde_json::to_string(&ev).expect("ser");
        assert!(json.contains("worker_completed"));
    }

    #[test]
    fn make_sse_event_serialises_budget_progress() {
        let ev = AgentEvent::BudgetProgress {
            spent_usd: 0.05,
            budget_usd: Some(1.0),
            workers_completed: 2,
            workers_total: 5,
        };
        let _ = make_sse_event(ev.clone(), 4);
        let json = serde_json::to_string(&ev).expect("ser");
        assert!(json.contains("budget_progress"));
        assert!(json.contains("\"workers_completed\":2"));
    }

    // W22 of docs/plans/worker-tools-spec.md: the server's run config is Plan
    // mode, so its workers (which follow the config's mode) are read-only.
    #[test]
    fn w22_orchestrate_run_config_is_plan_mode_with_read_only_workers() {
        let provider: Arc<dyn ModelProvider> =
            Arc::new(hone_providers::MockProvider::new(vec!["x".into()]));
        let config = build_lead_agent_config(
            provider,
            ModelId::new("mock:test"),
            std::path::PathBuf::from("."),
            None,
        );

        assert_eq!(config.mode, AgentMode::Plan);
        // What a Plan-mode worker is left with: the read-only tools only.
        let mut names: Vec<String> = hone_core::read_only_registry(&config.tools)
            .names()
            .into_iter()
            .map(str::to_owned)
            .collect();
        names.sort();
        assert_eq!(names, vec!["glob", "grep", "read_file"]);
    }

    fn cr9_receipt(turn: u32, call: u32) -> hone_proto::ContextReceipt {
        hone_proto::ContextReceipt {
            turn,
            call,
            model: "mock:test".to_owned(),
            request_sha256: "ab".repeat(32),
            blocks: vec![],
            dropped: vec![],
            compaction: vec![],
            tools_offered: vec!["read_file".to_owned()],
            history_len: 0,
            history_root: String::new(),
            token_ratio: 1.0,
            tool_results_cut: 0,
        }
    }

    // CR9 of docs/plans/context-receipts-spec.md: a context receipt has its own SSE name.
    #[test]
    fn cr9_make_sse_event_names_a_context_assembled_event() {
        let ev = AgentEvent::ContextAssembled { receipt: cr9_receipt(1, 1) };
        let frame = format!("{:?}", make_sse_event(ev, 3));
        assert!(frame.contains("event: context_assembled"), "{frame}");
        assert!(!frame.contains("event: unknown"), "{frame}");
    }

    // U11 of docs/plans/usage-and-pricing-spec.md: the unpriced-model event has its own SSE name.
    #[test]
    fn u11_make_sse_event_names_an_unpriced_model_event() {
        let ev = AgentEvent::UnpricedModel {
            model: "ollama:llama3".into(),
        };
        let frame = format!("{:?}", make_sse_event(ev, 3));
        assert!(frame.contains("event: unpriced_model"), "{frame}");
        assert!(!frame.contains("event: unknown"), "{frame}");
    }

    // U5: no phantom Sonnet price for a model that has no entry (the process-wide price lookup
    // prices the calls; the config's own pricing is only a placeholder).
    #[test]
    fn u5_the_lead_config_should_not_hard_code_sonnet_prices() {
        let provider: Arc<dyn ModelProvider> = Arc::new(hone_providers::MockProvider::new(vec![]));
        let config = build_lead_agent_config(
            provider,
            ModelId::new("openai:model-without-an-entry"),
            std::path::PathBuf::from("."),
            None,
        );
        assert_ne!(
            (config.pricing.input_per_million, config.pricing.output_per_million),
            (3.0, 15.0),
            "an unpriced model must not be costed as Sonnet"
        );
    }

    // W7 of docs/plans/memory-write-tool-spec.md: a memory write has its own SSE name.
    #[test]
    fn w7_make_sse_event_names_a_memory_written_event() {
        let ev = AgentEvent::MemoryWritten {
            id: "0190-abc".to_owned(),
            kind: "feedback".to_owned(),
            status: "added".to_owned(),
        };
        let frame = format!("{:?}", make_sse_event(ev, 3));
        assert!(frame.contains("event: memory_written"), "{frame}");
        assert!(!frame.contains("event: unknown"), "{frame}");
    }
}
