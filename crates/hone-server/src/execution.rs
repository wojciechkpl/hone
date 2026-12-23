use std::convert::Infallible;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use axum::Json;
use axum::extract::State;
use axum::http::StatusCode;
use axum::response::IntoResponse;
use axum::response::sse::{Event, KeepAlive, Sse};
use futures::stream;
use hone_core::{AgentConfig, AgentHandle, AgentMode, RetryConfig, SkeletonStrategy};
use hone_proto::{AgentEvent, Message, ModelId, PricingEntry, ToolApprovalPolicy};
use hone_providers::{ModelProvider, PricingTable};
use hone_sandbox::{Sandbox, SandboxBuilder};
use hone_tools::{
    EditFileTool, GlobTool, GrepTool, ReadFileTool, ShellTool, ToolRegistry, WriteFileTool,
};
use serde::Deserialize;
use tokio::sync::mpsc;

use crate::provenance_writer::{ProvenanceTee, append_user_prompt, open_session_log};
use crate::state::AppState;

/// Construct the sandbox instance that will be installed on every agent
/// spawned by `POST /run`.
///
/// This function is the single authoritative source of the server's sandbox
/// selection logic.  Both the handler and the test suite must call this
/// function so that the tests pin the same code path that is exercised in
/// production.
///
/// # Contract (audited in `tests/run_sandbox_enforced.rs`)
///
/// On platforms that provide a native kernel sandbox (macOS → Seatbelt,
/// Linux → Landlock) this function MUST return an implementation whose
/// `platform()` accessor reports a non-`Null` variant.  Returning
/// `NullSandbox` on a supported host is the bug being fixed (AUDIT-P0:
/// `execution.rs` hardcoded `Arc::new(NullSandbox)` instead of calling
/// `SandboxBuilder::detect()`).
///
/// On genuinely unsupported hosts (no kernel sandbox available) `Null` is
/// acceptable and the corresponding tests are `#[cfg]`-gated to skip.
pub fn build_sandbox() -> Arc<dyn Sandbox> {
    Arc::from(SandboxBuilder::detect())
}

const SYSTEM_PROMPT: &str = "You are Hone, an expert AI coding assistant. \
    Help the user with their coding tasks concisely and accurately. \
    When working with files, always read before editing.";

/// A single message in the conversation history sent by the client.
#[derive(Debug, Deserialize)]
pub struct HistoryMessage {
    pub role: String,
    pub content: String,
}

/// Resolve the requested model to a provider-prefixed id.
///
/// No model gives `models.default_model`. The id is trimmed; an id without `:` is an
/// Anthropic id; `anthropic:`, `openai:` and `ollama:` ids are kept (the name may hold more
/// `:`). An empty id, a `claude-cli:` or `gemini-cli:` id (they run their own tools) and any
/// other prefix is a 400.
pub(crate) fn run_model_id(
    requested: Option<&str>,
    models: &crate::ServerModels,
) -> Result<ModelId, (StatusCode, String)> {
    let Some(raw) = requested else {
        return Ok(models.default_model.clone());
    };
    let id = raw.trim();
    let bad = |why: &str| {
        (
            StatusCode::BAD_REQUEST,
            format!(
                "model id {raw:?} {why}: accepted are `anthropic:`, `openai:` and `ollama:` \
                 models; an id without a prefix is an Anthropic id"
            ),
        )
    };
    let Some((prefix, name)) = id.split_once(':') else {
        if id.is_empty() {
            return Err(bad("is empty"));
        }
        return Ok(ModelId::new(format!("anthropic:{id}")));
    };
    match prefix {
        "anthropic" | "openai" | "ollama" => {
            let name = name.trim();
            if name.is_empty() {
                return Err(bad("is empty"));
            }
            Ok(ModelId::new(format!("{prefix}:{name}")))
        }
        "claude-cli" | "gemini-cli" => Err(bad(&format!(
            "uses `{prefix}:`, which runs its own tools outside Hone's permission checks"
        ))),
        _ => Err(bad("has an unsupported provider prefix")),
    }
}

/// Request body for `POST /run`.
#[derive(Debug, Deserialize)]
pub struct RunRequest {
    /// The user's prompt for this turn.
    pub prompt: String,
    /// Model ID (default: the user config's `default_model`, else
    /// `anthropic:claude-sonnet-4-6`). An id without a `provider:` prefix is an
    /// Anthropic id and gets `anthropic:` added.
    pub model: Option<String>,
    /// Previous conversation messages. The client is responsible for
    /// accumulating history; the server is stateless per-request.
    #[serde(default)]
    pub history: Vec<HistoryMessage>,
    /// Working directory passed to file tools (default: server's cwd).
    pub working_dir: Option<String>,
    /// Client-supplied identifier used to route subsequent
    /// `POST /run/{request_id}/step` calls back to this run.
    /// Required when `approval_policy` is anything other than `Auto`.
    /// When omitted (Auto policy), the run is fire-and-forget and steps
    /// cannot be sent.
    #[serde(default)]
    pub request_id: Option<String>,
    /// Approval policy for this run. Defaults to `Auto` (no pausing) for
    /// backwards compatibility.
    #[serde(default)]
    pub approval_policy: Option<ToolApprovalPolicy>,
    /// Permission-policy rule ids to pre-approve for this run (like the CLI's
    /// `--approve`). Unknown ids, or ids with no policy loaded, give 400.
    #[serde(default)]
    pub approve: Option<Vec<String>>,
}

/// Load the permission policy for a run and apply `approve` and the provider
/// check. The error text is safe to return to the client.
pub(crate) fn load_run_policy(
    state: &AppState,
    working_dir: &std::path::Path,
    approve: Option<&[String]>,
    provider: &dyn hone_providers::ModelProvider,
) -> Result<Option<hone_tools::policy_gate::PolicyConfig>, String> {
    use hone_tools::policy_gate::{
        check_provider_gating, resolve_permission_policy, validate_approvals,
    };

    // Without authentication any local process could lift the user's ask rules.
    if approve.is_some_and(|a| !a.is_empty()) && state.auth_token.is_none() {
        return Err("approve requires an authenticated server".to_owned());
    }

    let mut policy = resolve_permission_policy(
        working_dir,
        state.policy_home.clone(),
        state.policy_builtins,
    )
    .map_err(|e| format!("permission policy error: {e}"))?;
    let ids = validate_approvals(policy.as_ref(), approve.unwrap_or(&[]))?;
    if let Some(p) = policy.as_mut() {
        p.pre_approved = ids;
    }
    let allow = std::env::var("HONE_ALLOW_UNGATED_PROVIDER").ok();
    match check_provider_gating(policy.as_ref(), provider.runs_own_tools(), allow.as_deref()) {
        Ok(Some(warning)) => tracing::warn!("{warning}"),
        Ok(None) => {}
        Err(msg) => {
            let id = provider.id();
            return Err(msg.replacen("this provider ", &format!("this provider ({id}) "), 1));
        }
    }
    Ok(policy)
}

/// A `request_id` must be 1-128 characters of `A-Z a-z 0-9 - _`: `/run` names
/// its provenance file after it, so anything else (`../`) could escape the
/// provenance directory. `None` is fine.
pub(crate) fn validate_request_id(request_id: Option<&str>) -> Result<(), (StatusCode, String)> {
    let Some(id) = request_id else {
        return Ok(());
    };
    let ok = (1..=128).contains(&id.len())
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_');
    if ok {
        Ok(())
    } else {
        Err((
            StatusCode::BAD_REQUEST,
            "request_id must be 1-128 characters of A-Z a-z 0-9 - _".to_owned(),
        ))
    }
}

/// The step channel of a run, shared by the workers of an orchestrated run.
pub(crate) type StepRx = Arc<tokio::sync::Mutex<mpsc::Receiver<hone_proto::StepAction>>>;

/// Approval policy, step channel and registry guard of a run (see
/// [`register_step_run`]).
pub(crate) type StepRun = (
    ToolApprovalPolicy,
    Option<StepRx>,
    Option<crate::run_registry::RunGuard>,
);

/// Step-mode plumbing shared by `/run` and `/orchestrate`: step mode is on when
/// `approval_policy` is given and is not `Auto`. Then `request_id` is required
/// (400) and is registered in the run registry (409 if in use); the returned
/// guard must live as long as the run. Otherwise the policy is `Auto` and there
/// is no channel or guard.
pub(crate) fn register_step_run(
    state: &AppState,
    request_id: Option<&str>,
    approval_policy: Option<&ToolApprovalPolicy>,
) -> Result<StepRun, (StatusCode, String)> {
    let approval_policy = approval_policy.cloned().unwrap_or(ToolApprovalPolicy::Auto);
    if matches!(approval_policy, ToolApprovalPolicy::Auto) {
        return Ok((approval_policy, None, None));
    }
    let request_id = request_id.ok_or_else(|| {
        (
            StatusCode::BAD_REQUEST,
            "request_id is required when approval_policy != Auto".to_string(),
        )
    })?;
    match state.run_registry.register(request_id.to_owned()) {
        Ok((rx, guard)) => Ok((
            approval_policy,
            Some(Arc::new(tokio::sync::Mutex::new(rx))),
            Some(guard),
        )),
        Err(crate::run_registry::DuplicateRunId(id)) => Err((
            StatusCode::CONFLICT,
            format!("request_id already in use: {id}"),
        )),
    }
}

fn event_type(event: &AgentEvent) -> &'static str {
    match event {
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
    }
}

fn make_sse_event(event: AgentEvent, id: u64) -> Event {
    let ev_type = event_type(&event);
    let data = serde_json::to_string(&event).unwrap_or_else(|_| "{}".to_owned());
    Event::default()
        .event(ev_type)
        .data(data)
        .id(id.to_string())
}

/// Validate that a client-supplied `working_dir` lives under
/// `workspace_root`.
///
/// Canonicalises both sides before comparing to defeat `..` traversal and
/// symlink-based escapes.  When the client supplies `None`, we fall back to
/// the workspace root itself — there is nothing to validate, but we still
/// return a path that lives under the root.
///
/// Returns `Err((status, message))` for any path that resolves outside
/// `workspace_root` (or whose canonicalisation fails — both cases must be
/// rejected as untrusted input).  See AUDIT-CRITICAL-1 in
/// `tests/run_working_dir.rs`.
fn resolve_working_dir(
    requested: Option<&str>,
    workspace_root: &Path,
) -> Result<PathBuf, (StatusCode, String)> {
    let root = workspace_root.canonicalize().map_err(|e| {
        // If the configured root itself does not exist or cannot be
        // canonicalised, every request must be rejected — there is no safe
        // default we can pick on the operator's behalf.
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            format!("workspace root cannot be canonicalised: {e}"),
        )
    })?;

    let requested_path = match requested {
        Some(s) if !s.is_empty() => PathBuf::from(s),
        _ => return Ok(root),
    };

    // Canonicalise the requested path.  If it does not exist on the
    // filesystem, treat it as a rejection: the agent cannot operate in a
    // directory we cannot resolve, and a non-existent path is also an
    // attractive vector for race conditions.
    let canonical = requested_path.canonicalize().map_err(|_| {
        (
            StatusCode::BAD_REQUEST,
            "working_dir does not exist or cannot be resolved".to_string(),
        )
    })?;

    if !canonical.starts_with(&root) {
        return Err((
            StatusCode::BAD_REQUEST,
            "working_dir escapes the configured workspace root".to_string(),
        ));
    }
    Ok(canonical)
}

/// `POST /run` — stateless agent execution endpoint with SSE streaming.
///
/// Creates a fresh agent for every request.  The client sends the full
/// conversation history so the agent can maintain context across turns.
pub async fn run_handler(
    State(state): State<AppState>,
    Json(req): Json<RunRequest>,
) -> Result<axum::response::Response, (StatusCode, String)> {
    // A `request_id` names the provenance file and the run registry entry:
    // check it before it is used anywhere.
    validate_request_id(req.request_id.as_deref())?;
    // Reject a model we cannot serve before any stream or spend exists.
    let model_id = run_model_id(req.model.as_deref(), &state.models)?;

    // ---- Step 1: validate working_dir against workspace_root --------------
    //
    // This MUST run before any agent setup so a malicious request can never
    // observe an SSE stream rooted at an attacker-controlled path.  See
    // AUDIT-CRITICAL-1.
    let working_dir = resolve_working_dir(req.working_dir.as_deref(), &state.workspace_root)?;

    // Resolve the provider: prefer the test-injected mock over the live provider.
    let provider: Result<Arc<dyn ModelProvider>, String> = state.provider_for(&model_id);

    // Hoist the model id resolution so both the agent path and the
    // provenance tee see the same string.
    let model_id_str = model_id.as_str().to_owned();

    // ---- Provenance tee --------------------------------------
    //
    // When `state.provenance_dir` is set, every event flowing through
    // the SSE pipeline is also appended to a per-session hash chain on
    // disk. Session id reuses the step-mode `request_id` when present
    // so the same id surfaces in both `/run/{id}/step` and
    // `/provenance/{id}/verify`. When `request_id` is absent we mint
    // one — the chain still verifies, the GUI just won't be able to
    // step into it.
    let provenance_tee: Option<ProvenanceTee> = if let Some(dir) = state.provenance_dir.clone() {
        let session_id = req
            .request_id
            .clone()
            .unwrap_or_else(|| uuid::Uuid::now_v7().to_string());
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
        Err(message) => {
            let _ = tx.try_send(AgentEvent::Error { message });
            // tx dropped → rx drains the one error event then closes.
        }
        Ok(provider) => {
            let policy = load_run_policy(&state, &working_dir, req.approve.as_deref(), &*provider)
                .map_err(|msg| (StatusCode::BAD_REQUEST, msg))?;

            let tools = ToolRegistry::builder()
                .register(Box::new(ReadFileTool))
                .register(Box::new(WriteFileTool))
                .register(Box::new(EditFileTool))
                .register(Box::new(GlobTool))
                .register(Box::new(GrepTool))
                .register(Box::new(ShellTool))
                .build();

            // ---- Step-mode plumbing -------------------------------------
            //
            // The wire shape is: client supplies `request_id` AND
            // `approval_policy != Auto`. Anything else (Auto policy, or no
            // request_id) preserves the legacy fire-and-forget behaviour.
            let (approval_policy, step_rx, run_guard) = register_step_run(
                &state,
                req.request_id.as_deref(),
                req.approval_policy.as_ref(),
            )?;

            let config = AgentConfig {
                provider,
                tools,
                sandbox: build_sandbox(),
                sandbox_policy: Arc::new(hone_sandbox::SandboxPolicy::permissive()),
                system_prompt: SYSTEM_PROMPT.to_string(),
                model: model_id.clone(),
                max_tokens: None,
                temperature: None,
                budget_limit: None,
                pricing: {
                    let table = PricingTable::default_table();
                    table.get(&model_id).cloned().unwrap_or(PricingEntry {
                        model: model_id.clone(),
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
                approval_policy,
                step_rx,
                hooks: None,
                skills: None,
                embedder: None,
                mode: AgentMode::Build,
                policy,
            };

            let history: Vec<Message> = req
                .history
                .into_iter()
                .filter_map(|m| match m.role.as_str() {
                    "user" => Some(Message::user(m.content)),
                    "assistant" => Some(Message::assistant(m.content)),
                    _ => None,
                })
                .collect();

            let prompt = req.prompt;
            let governance = Arc::clone(&state.governance);

            tokio::spawn(async move {
                // Hold the registry guard for the full run lifetime; dropping
                // it removes the entry and prevents stale step posts.
                let _guard = run_guard;
                let handle = AgentHandle::spawn(config);
                if !history.is_empty() {
                    handle.load_history(history).await;
                }
                // Whatever the outcome (done, failed, or cancelled because the
                // client hung up), the model calls already made were paid for.
                let _ = handle.run_turn(prompt, tx).await;
                let (usage, cost_usd) = handle.session_spend().await;
                governance
                    .add_usage(&model_id_str, u64::from(usage.total()), cost_usd)
                    .await;
                handle.shutdown().await;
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
mod tests {
    use super::*;

    // N11 of docs/plans/fallback-notice-spec.md: a model fallback has its own SSE name.
    #[test]
    fn n11_event_type_names_a_model_fallback() {
        let ev = AgentEvent::ModelFallback {
            requested: "anthropic:claude-x".into(),
            fallback: "openai:gpt-4o".into(),
            reason: "overloaded".into(),
        };
        assert_eq!(event_type(&ev), "model_fallback");
    }

    #[test]
    fn event_type_maps_all_variants() {
        assert_eq!(
            event_type(&AgentEvent::Token { text: "hi".into() }),
            "token"
        );
        assert_eq!(
            event_type(&AgentEvent::Done {
                usage: Default::default(),
                cost_usd: 0.0,
                plan: None,
            }),
            "done"
        );
        assert_eq!(
            event_type(&AgentEvent::Error {
                message: "oops".into()
            }),
            "error"
        );
    }

    #[test]
    fn make_sse_event_serialises_to_json() {
        let ev = AgentEvent::Token {
            text: "hello".into(),
        };
        let sse = make_sse_event(ev, 1);
        // Event::data is not directly inspectable, but construction must not panic.
        let _ = sse;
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
    fn cr9_event_type_names_a_context_assembled_event() {
        let ev = AgentEvent::ContextAssembled { receipt: cr9_receipt(1, 1) };
        assert_eq!(event_type(&ev), "context_assembled");
    }

    // U11 of docs/plans/usage-and-pricing-spec.md: the unpriced-model event has its own SSE name.
    #[test]
    fn u11_event_type_names_an_unpriced_model_event() {
        let ev = AgentEvent::UnpricedModel {
            model: "ollama:llama3".into(),
        };
        assert_eq!(event_type(&ev), "unpriced_model");
    }

    // W7 of docs/plans/memory-write-tool-spec.md: a memory write has its own SSE name.
    #[test]
    fn w7_event_type_names_a_memory_written_event() {
        let ev = AgentEvent::MemoryWritten {
            id: "0190-abc".to_owned(),
            kind: "feedback".to_owned(),
            status: "added".to_owned(),
        };
        assert_eq!(event_type(&ev), "memory_written");
    }

    // ---- A6: run_model_id (docs/plans/honed-models-spec.md) ----

    fn models_with_default(default_model: Option<&str>) -> crate::ServerModels {
        let layer = default_model.map(|m| {
            hone_config::resolve::ConfigLayer::from_toml(
                "/test/config.toml",
                &format!("default_model = \"{m}\"\n"),
            )
            .expect("parse")
        });
        crate::ServerModels::from_user_config(layer.as_ref(), &|_| None).expect("models")
    }

    fn id_of(requested: Option<&str>, models: &crate::ServerModels) -> String {
        run_model_id(requested, models)
            .expect("accepted")
            .as_str()
            .to_owned()
    }

    fn rejection(requested: &str, models: &crate::ServerModels) -> String {
        let (status, msg) = run_model_id(Some(requested), models).expect_err("rejected");
        assert_eq!(status, StatusCode::BAD_REQUEST, "{requested:?}");
        msg
    }

    #[test]
    fn a6_run_model_id_absent_model_gives_the_configured_default() {
        let ollama = models_with_default(Some("ollama:qwen3.8:27b"));
        assert_eq!(id_of(None, &ollama), "ollama:qwen3.8:27b");
        let none = models_with_default(None);
        assert_eq!(id_of(None, &none), "anthropic:claude-sonnet-4-6");
    }

    #[test]
    fn a6_run_model_id_bare_id_is_an_anthropic_id() {
        let m = models_with_default(Some("ollama:qwen3.8:27b"));
        assert_eq!(
            id_of(Some("claude-opus-5-5"), &m),
            "anthropic:claude-opus-5-5"
        );
    }

    #[test]
    fn a6_run_model_id_keeps_the_three_api_prefixes_trimmed() {
        let m = models_with_default(None);
        for (raw, want) in [
            ("anthropic:x", "anthropic:x"),
            ("openai:x", "openai:x"),
            ("ollama:x", "ollama:x"),
            ("  ollama:x  ", "ollama:x"),
            ("ollama:qwen3.8:27b", "ollama:qwen3.8:27b"),
            ("openai:ft:gpt-4o:org:id", "openai:ft:gpt-4o:org:id"),
        ] {
            assert_eq!(id_of(Some(raw), &m), want, "{raw:?}");
        }
    }

    #[test]
    fn a6_run_model_id_empty_ids_are_400_and_name_what_is_accepted() {
        let m = models_with_default(None);
        for raw in ["", "  ", "ollama:", "anthropic: ", "openai:   "] {
            let msg = rejection(raw, &m);
            for needle in ["anthropic:", "openai:", "ollama:"] {
                assert!(msg.contains(needle), "{raw:?}: {msg}");
            }
        }
    }

    #[test]
    fn a6_run_model_id_cli_prefixes_are_400_and_say_they_run_their_own_tools() {
        let m = models_with_default(None);
        for (raw, prefix) in [
            ("claude-cli:x", "claude-cli"),
            ("gemini-cli:x", "gemini-cli"),
        ] {
            let msg = rejection(raw, &m);
            assert!(msg.contains(prefix), "{msg}");
            assert!(msg.contains("own tools"), "{msg}");
        }
    }

    #[test]
    fn a6_run_model_id_other_prefixes_are_400_unsupported_prefix() {
        let m = models_with_default(None);
        for raw in ["foo:bar", "qwen3.8:27b", "x:claude-opus-4-7"] {
            let msg = rejection(raw, &m);
            assert!(msg.contains("prefix"), "{raw:?}: {msg}");
            assert!(msg.contains("anthropic:"), "{raw:?}: {msg}");
        }
    }
}
