/// Maximum request body size enforced at the router level for ALL routes.
///
/// Chosen to be above Axum 0.8's implicit per-extractor `DefaultBodyLimit`
/// of 2 MiB so that legitimate `POST /run` payloads at the 2 MiB boundary
/// continue to reach the `Json<T>` extractor, while bodies well above any
/// sane limit (e.g. 16 MiB) are rejected with `413 Payload Too Large` before
/// any handler logic runs — including routes that have no body extractor at
/// all (e.g. `POST /sessions`).
pub const HONE_MAX_BODY_BYTES: usize = 4 * 1024 * 1024; // 4 MiB

pub mod agent_executor;
pub mod auth;
pub mod worker_pool;
pub mod shutdown;
pub mod bore_tunnel;
pub mod collaborative;
pub mod distributed;
pub mod distributed_reaper;
pub mod distributed_routes;
pub mod collaborative_routes;
pub mod discovery;
pub mod error;
pub mod eval_routes;
pub mod execution;
pub mod files_routes;
pub mod governance;
pub mod governance_routes;
pub mod host_check;
pub mod mcp_routes;
pub mod memory_routes;
pub mod models;
pub mod openapi;
pub mod orchestration;
pub mod provenance_routes;
pub mod provenance_writer;
pub mod rate_limit;
pub mod routes;
pub mod run_registry;
pub mod sandbox_routes;
pub mod scheduler;
pub mod session;
pub mod session_storage;
pub mod sqlite_session;
pub mod sse;
pub mod state;
pub mod tunnel;
pub mod tunnel_routes;
pub mod web;
pub mod webui;

pub use bore_tunnel::BoreTunnelManager;
pub use agent_executor::AgentTaskExecutor;
pub use shutdown::{
    ShutdownOptions, ShutdownReport, WorkerShutdown, parse_shutdown_grace, serve_until_shutdown,
};
pub use worker_pool::{ExecutionOutcome, TaskExecutor, WorkerPool};
#[cfg(any(test, feature = "test-stub"))]
pub use worker_pool::MockExecutor;
pub use collaborative::{CollaborativeStore, Participant, ParticipantRole};
pub use distributed::{
    ClaimedTask, CompletionPayload, DistributedError, DistributedTaskStore, TaskResultRow,
    TaskState, WorkerId,
};
pub use distributed_reaper::spawn_lease_reaper;
pub use distributed_routes::distributed_router;
pub use execution::build_sandbox;
pub use governance::{GovernanceStore, ModelUsage, TeamMember, TeamPolicy, TeamUsage};
pub use openapi::ApiDoc;
pub use models::ServerModels;
pub use host_check::{HostAllowlist, HostAllowlistError};
pub use rate_limit::RateLimiter;
pub use routes::router;
pub use run_registry::{DuplicateRunId, RunGuard, RunRegistry, StepResult};
pub use session_storage::SessionStorage;
pub use sqlite_session::SqliteSessionStore;
pub use state::{AppState, resolve_policy_builtins, resolve_policy_home};
pub use tunnel::{MockTunnelManager, TunnelManager};

/// The price lookup `honed` installs as the process default: the default
/// pricing table with the user's `[pricing."provider:model"]` entries on top
/// (a project file's `[pricing]` is ignored, as in the CLI).
pub fn build_price_lookup(
    user: Option<&hone_config::resolve::ConfigLayer>,
    project: Option<&hone_config::resolve::ConfigLayer>,
) -> Result<hone_core::PriceLookup, hone_config::ConfigError> {
    let effective = hone_config::resolve::resolve(user, project, None, &|_| None)?;
    let mut table = hone_providers::PricingTable::default_table();
    for entry in effective.pricing {
        table.insert(entry);
    }
    Ok(std::sync::Arc::new(move |model: &hone_proto::ModelId| {
        table.get(model).cloned()
    }))
}
