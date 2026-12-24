use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use hone_proto::ModelId;
use hone_providers::ModelProvider;

use crate::collaborative::CollaborativeStore;
use crate::distributed::DistributedTaskStore;
use crate::governance::GovernanceStore;
use crate::rate_limit::RateLimiter;
use crate::run_registry::RunRegistry;
use crate::session::SessionStore;
use crate::session_storage::SessionStorage;
use crate::tunnel::{MockTunnelManager, TunnelManager};
use hone_eval::EvalRunStore;
use hone_memory::MemoryStore;

/// Default: 100 requests per minute per client — generous enough that existing
/// tests never hit the ceiling.
const DEFAULT_RATE_LIMIT: u32 = 100;
const DEFAULT_RATE_WINDOW: Duration = Duration::from_secs(60);

/// Resolve the default workspace root used when the operator does not supply
/// one explicitly.  Falls back to `/` only if `current_dir()` fails — the
/// same fallback used by the agent code path.
fn default_workspace_root() -> PathBuf {
    std::env::current_dir()
        .and_then(|p| p.canonicalize().or(Ok(p)))
        .unwrap_or_else(|_| PathBuf::from("/"))
}

/// Whether `HONE_POLICY_BUILTINS` is exactly `1` (read from the environment).
pub fn resolve_policy_builtins() -> bool {
    let value = std::env::var(hone_tools::policy_gate::POLICY_BUILTINS_ENV).ok();
    if let Some(w) = hone_tools::policy_gate::builtins_env_warning(value.as_deref()) {
        tracing::warn!("{w}");
    }
    hone_tools::policy_gate::builtins_enabled(value.as_deref())
}

/// Home directory used to find the user-level permission policy:
/// `$HOME` if absolute, else the passwd entry.
pub fn resolve_policy_home() -> Option<PathBuf> {
    hone_tools::policy_gate::default_policy_home()
}

#[derive(Clone)]
pub struct AppState {
    pub sessions: Arc<SessionStorage>,
    /// If `Some`, all requests must include a matching `Authorization: Bearer <token>` header.
    pub auth_token: Option<String>,
    pub tunnel_manager: Arc<dyn TunnelManager>,
    pub governance: Arc<GovernanceStore>,
    pub collaborative: Arc<CollaborativeStore>,
    pub rate_limiter: RateLimiter,
    /// Anthropic API key from `ANTHROPIC_API_KEY` env var. Drives `POST /run`.
    pub provider_key: Option<String>,
    /// Allowed root for `POST /run`'s `working_dir` field.  Any client-supplied
    /// `working_dir` is canonicalized and required to live under this prefix;
    /// requests outside it are rejected with `400 BAD REQUEST` before any
    /// agent is spawned.  Defaults to the server process's `current_dir()`
    /// (canonicalized).  See AUDIT-CRITICAL-1 / `tests/run_working_dir.rs`.
    pub workspace_root: PathBuf,
    /// Bearer tokens whose holders carry the "admin" role.  Any token NOT in
    /// this set is treated as non-admin regardless of whether it passes the
    /// `auth_token` gate.  When the set is empty (the default), no caller is
    /// admin — operators must explicitly opt in by populating the set.
    /// Wrapped in `Arc` so cloning `AppState` is cheap (O(1)) even with large sets.
    pub admin_tokens: Arc<HashSet<String>>,
    /// Optional provider override used by tests to avoid live API calls.
    /// When `Some`, `run_handler` uses this instead of `AnthropicProvider`.
    pub mock_provider: Option<Arc<dyn ModelProvider>>,
    /// When Some, /distributed/* endpoints are enabled.
    pub distributed_store: Option<Arc<DistributedTaskStore>>,
    /// In-flight step-mode runs. `POST /run/{id}/step` looks up the
    /// corresponding `mpsc::Sender<StepAction>` here. Always populated;
    /// the registry is empty when no step-mode runs are active.
    pub run_registry: RunRegistry,
    /// Optional memory store. When set, `GET /memory` and friends serve
    /// data; otherwise they return 503 Service Unavailable.
    /// Wired by the daemon at startup if `HONE_MEMORY_DB` is set.
    pub memory_store: Option<Arc<dyn MemoryStore>>,
    /// Optional directory under which provenance log files (`*.jsonl`)
    /// are discoverable. When `None`, `GET /provenance*` endpoints
    /// return 503. Wired from `HONE_PROVENANCE_DIR` by the daemon.
    pub provenance_dir: Option<PathBuf>,
    /// Optional eval-history store. When `None`, `GET /evals*` endpoints
    /// return 503. Wired from `HONE_EVAL_HISTORY_DB` by the daemon.
    pub eval_history: Option<Arc<EvalRunStore>>,
    /// Override for the user-level recipes directory.  When `Some`, the
    /// `POST /recipes` handler writes here and `GET /recipes` searches here
    /// instead of the default `~/.config/hone/recipes/`.  Primarily used
    /// by tests to redirect writes away from the real config directory.
    pub recipes_user_dir: Option<PathBuf>,
    /// Home directory searched for `~/.config/hone/permissions.toml`.
    /// Resolved once at construction; `with_mock_provider` clears it so a
    /// developer's own policy never leaks into tests.
    pub policy_home: Option<PathBuf>,
    /// Load the built-in permission rules (`HONE_POLICY_BUILTINS=1`). Read once
    /// when the state is built; `with_mock_provider` turns it off.
    pub policy_builtins: bool,
    /// The default model and provider settings from the user `config.toml`.
    pub models: Arc<crate::ServerModels>,
    /// Host names the server answers to (H1 only by default).
    pub allowed_hosts: crate::HostAllowlist,
}

impl AppState {
    pub fn new(auth_token: Option<String>) -> Self {
        Self {
            sessions: Arc::new(SessionStorage::InMemory(SessionStore::new())),
            auth_token,
            tunnel_manager: Arc::new(MockTunnelManager::new()),
            governance: GovernanceStore::new(),
            collaborative: Arc::new(CollaborativeStore::new()),
            rate_limiter: RateLimiter::new(DEFAULT_RATE_LIMIT, DEFAULT_RATE_WINDOW),
            provider_key: std::env::var("ANTHROPIC_API_KEY").ok(),
            workspace_root: default_workspace_root(),
            admin_tokens: Arc::new(HashSet::new()),
            mock_provider: None,
            distributed_store: None,
            run_registry: RunRegistry::new(),
            memory_store: None,
            provenance_dir: None,
            eval_history: None,
            recipes_user_dir: None,
            policy_home: resolve_policy_home(),
            policy_builtins: resolve_policy_builtins(),
            models: Arc::new(crate::ServerModels::default()),
            allowed_hosts: crate::HostAllowlist::default(),
        }
    }

    pub fn with_sessions(auth_token: Option<String>, sessions: Arc<SessionStorage>) -> Self {
        Self {
            sessions,
            auth_token,
            tunnel_manager: Arc::new(MockTunnelManager::new()),
            governance: GovernanceStore::new(),
            collaborative: Arc::new(CollaborativeStore::new()),
            rate_limiter: RateLimiter::new(DEFAULT_RATE_LIMIT, DEFAULT_RATE_WINDOW),
            provider_key: std::env::var("ANTHROPIC_API_KEY").ok(),
            workspace_root: default_workspace_root(),
            admin_tokens: Arc::new(HashSet::new()),
            mock_provider: None,
            distributed_store: None,
            run_registry: RunRegistry::new(),
            memory_store: None,
            provenance_dir: None,
            eval_history: None,
            recipes_user_dir: None,
            policy_home: resolve_policy_home(),
            policy_builtins: resolve_policy_builtins(),
            models: Arc::new(crate::ServerModels::default()),
            allowed_hosts: crate::HostAllowlist::default(),
        }
    }

    pub fn with_tunnel_manager(
        auth_token: Option<String>,
        tunnel_manager: Arc<dyn TunnelManager>,
    ) -> Self {
        Self {
            sessions: Arc::new(SessionStorage::InMemory(SessionStore::new())),
            auth_token,
            tunnel_manager,
            governance: GovernanceStore::new(),
            collaborative: Arc::new(CollaborativeStore::new()),
            rate_limiter: RateLimiter::new(DEFAULT_RATE_LIMIT, DEFAULT_RATE_WINDOW),
            provider_key: std::env::var("ANTHROPIC_API_KEY").ok(),
            workspace_root: default_workspace_root(),
            admin_tokens: Arc::new(HashSet::new()),
            mock_provider: None,
            distributed_store: None,
            run_registry: RunRegistry::new(),
            memory_store: None,
            provenance_dir: None,
            eval_history: None,
            recipes_user_dir: None,
            policy_home: resolve_policy_home(),
            policy_builtins: resolve_policy_builtins(),
            models: Arc::new(crate::ServerModels::default()),
            allowed_hosts: crate::HostAllowlist::default(),
        }
    }

    /// Build a state with a custom tunnel manager.
    pub fn with_tunnel(mut self, tunnel_manager: Arc<dyn TunnelManager>) -> Self {
        self.tunnel_manager = tunnel_manager;
        self
    }

    /// Build a state with a custom rate limiter (useful for tests).
    pub fn with_rate_limiter(mut self, limiter: RateLimiter) -> Self {
        self.rate_limiter = limiter;
        self
    }

    /// Override the provider key (useful for tests).
    pub fn with_provider_key(mut self, key: Option<String>) -> Self {
        self.provider_key = key;
        self
    }

    /// Answer to these host names (see `HostAllowlist`).
    pub fn with_allowed_hosts(mut self, hosts: crate::HostAllowlist) -> Self {
        self.allowed_hosts = hosts;
        self
    }

    /// Use these model settings. `provider_key` becomes exactly the configured Anthropic key:
    /// the variable `api_key_env` names, else `ANTHROPIC_API_KEY`, and `None` when that is
    /// unset or empty (no fallback to `ANTHROPIC_API_KEY` when `api_key_env` names another).
    /// `with_provider_key` still overrides it afterwards.
    pub fn with_models(mut self, models: crate::ServerModels) -> Self {
        self.provider_key = models.effective.anthropic.api_key.clone();
        self.models = Arc::new(models);
        self
    }

    /// The provider for `model`. The test mock wins for every model.
    ///
    /// A missing key is `Err("{VAR} is not configured on this server.")`.
    pub fn provider_for(&self, model: &ModelId) -> Result<Arc<dyn ModelProvider>, String> {
        if let Some(mock) = &self.mock_provider {
            return Ok(Arc::clone(mock));
        }
        let eff = &self.models.effective;
        if model.provider() == Some("anthropic") {
            // `provider_key` is the Anthropic key honed uses (it may be overridden).
            return match self.provider_key.clone() {
                Some(key) => Ok(Arc::new(hone_providers::from_settings::anthropic_provider(
                    eff, key,
                ))),
                None => Err(format!(
                    "{} is not configured on this server.",
                    eff.anthropic
                        .api_key_env
                        .as_deref()
                        .unwrap_or("ANTHROPIC_API_KEY")
                )),
            };
        }
        hone_providers::from_settings::api_provider(model, eff).map_err(|e| e.to_string())
    }

    /// Override the allowed workspace root for `POST /run`.  Useful when an
    /// operator wants to scope sessions to a project directory rather than
    /// the server's cwd.
    pub fn with_workspace_root(mut self, root: PathBuf) -> Self {
        self.workspace_root = root;
        self
    }

    /// Populate the set of bearer tokens whose holders carry the "admin" role.
    ///
    /// Only callers presenting a token from this set are permitted to call
    /// `POST /team/policy`.  An empty set (the default) means no caller is
    /// admin — operators must explicitly opt in.
    pub fn with_admin_tokens(mut self, tokens: HashSet<String>) -> Self {
        self.admin_tokens = Arc::new(tokens);
        self
    }

    /// Inject a test-only provider that replaces `AnthropicProvider` in
    /// `run_handler`.  Allows driving the full `/run` → usage-tracking path
    /// without a live API key.
    pub fn with_mock_provider(mut self, p: Arc<dyn ModelProvider>) -> Self {
        self.mock_provider = Some(p);
        self.policy_home = None;
        self.policy_builtins = false;
        self
    }

    /// Attach a distributed task store, enabling the `/distributed/*` endpoints.
    pub fn with_distributed_store(mut self, store: Arc<DistributedTaskStore>) -> Self {
        self.distributed_store = Some(store);
        self
    }

    /// Attach a memory store, enabling the `/memory*` endpoints.
    pub fn with_memory_store(mut self, store: Arc<dyn MemoryStore>) -> Self {
        self.memory_store = Some(store);
        self
    }

    /// Attach a provenance directory, enabling the `/provenance*` endpoints.
    pub fn with_provenance_dir(mut self, dir: PathBuf) -> Self {
        self.provenance_dir = Some(dir);
        self
    }

    /// Attach an eval history store, enabling the `/evals*` endpoints.
    pub fn with_eval_history(mut self, store: Arc<EvalRunStore>) -> Self {
        self.eval_history = Some(store);
        self
    }

    /// Override the user-level recipes directory used by `POST /recipes` and
    /// `GET /recipes`.  Primarily for tests to avoid writing to the real
    /// `~/.config/hone/recipes/` directory.
    pub fn with_recipes_user_dir(mut self, dir: PathBuf) -> Self {
        self.recipes_user_dir = Some(dir);
        self
    }
}
