//! Tauri commands invoked by the frontend (`window.__TAURI__.core.invoke`).
//!
//! Naming convention: `daemon_*` for the local sidecar lifecycle.

use std::sync::Arc;
use std::time::Duration;

use parking_lot::Mutex;
use serde::Serialize;

use crate::config::{DaemonMode, DaemonProfile, DesktopConfig, LEGACY_SIDECAR_NAME};
use crate::runtime::{RunRegistry, RunRequest};
use crate::supervisor::{SidecarSupervisor, SupervisorError};

/// Shared state managed by Tauri.
pub struct DaemonState {
    pub(crate) cfg: Mutex<DesktopConfig>,
    pub(crate) sidecar: Arc<Mutex<Option<SidecarSupervisor>>>,
    pub(crate) external: Mutex<Option<ExternalDaemon>>,
}

#[derive(Clone)]
pub(crate) struct ExternalDaemon {
    pub url: String,
    pub token: Option<String>,
}

impl std::fmt::Debug for ExternalDaemon {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let Self { url, token } = self;
        f.debug_struct("ExternalDaemon")
            .field("url", url)
            .field("token", &crate::redact::RedactedOpt(token))
            .finish()
    }
}

impl DaemonState {
    pub fn new(cfg: DesktopConfig) -> Self {
        // Seed the active external slot from the active profile if it
        // happens to be External. Sidecar profiles only become live when
        // `daemon_start` runs.
        let external = match cfg.active_profile().map(|p| &p.mode) {
            Some(DaemonMode::External { url, token }) => Some(ExternalDaemon {
                url: url.clone(),
                token: token.clone(),
            }),
            _ => None,
        };
        Self {
            cfg: Mutex::new(cfg),
            sidecar: Arc::new(Mutex::new(None)),
            external: Mutex::new(external),
        }
    }
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "snake_case")]
pub struct DaemonStatus {
    pub mode: &'static str,
    pub url: Option<String>,
    pub healthy: bool,
    pub pid: Option<u32>,
}

#[tauri::command]
pub async fn daemon_status(state: tauri::State<'_, DaemonState>) -> Result<DaemonStatus, String> {
    let sidecar_info = { state.sidecar.lock().as_ref().map(|s| s.info().clone()) };
    if let Some(info) = sidecar_info {
        let healthy = http_health(&info.url, info.bearer_token.as_deref()).await;
        return Ok(DaemonStatus {
            mode: "sidecar",
            url: Some(info.url),
            healthy,
            pid: Some(info.pid),
        });
    }
    let external = { state.external.lock().clone() };
    if let Some(ext) = external {
        let healthy = http_health(&ext.url, ext.token.as_deref()).await;
        return Ok(DaemonStatus {
            mode: "external",
            url: Some(ext.url),
            healthy,
            pid: None,
        });
    }
    Ok(DaemonStatus { mode: "none", url: None, healthy: false, pid: None })
}

/// Whether the app should start its own `honed` at launch. The active profile
/// (which falls back to the first one) is authoritative when there is one:
/// sidecar starts it, external never does. With no profile, the web view's saved
/// mode decides: only `"sidecar"` starts it.
pub fn should_autostart(saved_mode: Option<&str>, cfg: &DesktopConfig) -> bool {
    match cfg.active_profile().map(|p| &p.mode) {
        Some(DaemonMode::Sidecar) => true,
        Some(DaemonMode::External { .. }) => false,
        None => saved_mode == Some("sidecar"),
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StartOutcome {
    Started,
    AlreadyRunning,
}

/// How long a start waits for `honed` to answer `/health`.
const HEALTH_TIMEOUT: Duration = Duration::from_secs(5);

/// Start the managed `honed` unless one is already running. The slot stays
/// locked while starting, so two callers never start two. On failure the slot
/// stays empty and nothing is left running. Writes no `desktop.json`.
pub fn start_sidecar(
    state: &DaemonState,
    honed_path: Option<std::path::PathBuf>,
    health_timeout: Duration,
) -> Result<StartOutcome, SupervisorError> {
    start_in_slot(&state.sidecar, honed_path, health_timeout)
}

type SidecarSlot = Arc<Mutex<Option<SidecarSupervisor>>>;

fn start_in_slot(
    slot: &SidecarSlot,
    honed_path: Option<std::path::PathBuf>,
    health_timeout: Duration,
) -> Result<StartOutcome, SupervisorError> {
    let mut slot = slot.lock();
    if let Some(sup) = slot.as_mut() {
        if sup.is_alive() {
            return Ok(StartOutcome::AlreadyRunning);
        }
        // Its honed has exited (is_alive reaped it): replace it.
        *slot = None;
    }
    let sup = SidecarSupervisor::start(honed_path, std::env::vars(), health_timeout)?;
    *slot = Some(sup);
    Ok(StartOutcome::Started)
}

/// [`start_sidecar`] for use inside a tokio runtime (the Tauri commands). The
/// start uses `reqwest::blocking`, which panics on a runtime worker and would
/// hold it for the whole health wait, so it runs on a blocking thread. The slot
/// is locked there for the whole start, so two callers still start one `honed`.
pub async fn start_sidecar_async(
    state: &DaemonState,
    honed_path: Option<std::path::PathBuf>,
    health_timeout: Duration,
) -> Result<StartOutcome, SupervisorError> {
    let slot = Arc::clone(&state.sidecar);
    tokio::task::spawn_blocking(move || start_in_slot(&slot, honed_path, health_timeout))
        .await
        .map_err(|e| SupervisorError::Io(std::io::Error::other(e.to_string())))?
}

/// The launch hook: start the sidecar if [`should_autostart`] says so.
pub fn boot_sidecar_if_wanted(
    state: &DaemonState,
    saved_mode: Option<&str>,
    honed_path: Option<std::path::PathBuf>,
    health_timeout: Duration,
) -> Result<Option<StartOutcome>, SupervisorError> {
    let wanted = should_autostart(saved_mode, &state.cfg.lock());
    if !wanted {
        return Ok(None);
    }
    start_sidecar(state, honed_path, health_timeout).map(Some)
}

/// [`boot_sidecar_if_wanted`] for use inside a tokio runtime.
pub async fn boot_sidecar_if_wanted_async(
    state: &DaemonState,
    saved_mode: Option<&str>,
    honed_path: Option<std::path::PathBuf>,
    health_timeout: Duration,
) -> Result<Option<StartOutcome>, SupervisorError> {
    let wanted = should_autostart(saved_mode, &state.cfg.lock());
    if !wanted {
        return Ok(None);
    }
    start_sidecar_async(state, honed_path, health_timeout)
        .await
        .map(Some)
}

/// Record that the managed daemon is the chosen one.
fn remember_sidecar_profile(state: &DaemonState) {
    let mut cfg = state.cfg.lock();
    ensure_named_profile(&mut cfg, LEGACY_SIDECAR_NAME, DaemonMode::Sidecar);
    let _ = cfg.set_active(LEGACY_SIDECAR_NAME);
    let _ = cfg.save();
}

#[tauri::command]
pub async fn daemon_start(state: tauri::State<'_, DaemonState>) -> Result<DaemonStatus, String> {
    start_sidecar_async(&state, None, HEALTH_TIMEOUT)
        .await
        .map_err(supervisor_err)?;
    remember_sidecar_profile(&state);
    daemon_status(state).await
}

/// Called by the frontend at launch with the web view's saved mode: starts the
/// managed daemon when the saved choice or the active profile says so.
#[tauri::command]
pub async fn daemon_boot(
    state: tauri::State<'_, DaemonState>,
    saved_mode: Option<String>,
) -> Result<DaemonStatus, String> {
    let started = boot_sidecar_if_wanted_async(&state, saved_mode.as_deref(), None, HEALTH_TIMEOUT)
        .await
        .map_err(supervisor_err)?;
    if started == Some(StartOutcome::Started) {
        remember_sidecar_profile(&state);
    }
    daemon_status(state).await
}

/// Insert a profile if absent; promote the existing one's mode if it
/// already exists with a different mode under the same name.
fn ensure_named_profile(cfg: &mut DesktopConfig, name: &str, mode: DaemonMode) {
    if let Some(existing) = cfg.daemons.iter_mut().find(|p| p.name == name) {
        existing.mode = mode;
    } else {
        let _ = cfg.add_profile(DaemonProfile {
            name: name.to_string(),
            mode,
        });
    }
}

/// Stop a supervisor on a blocking thread: it can take about 5 s.
async fn stop_blocking(sup: SidecarSupervisor) -> Result<(), SupervisorError> {
    tokio::task::spawn_blocking(move || sup.shutdown())
        .await
        .map_err(|e| SupervisorError::Io(std::io::Error::other(e.to_string())))?
}

#[tauri::command]
pub async fn daemon_stop(state: tauri::State<'_, DaemonState>) -> Result<DaemonStatus, String> {
    let taken = { state.sidecar.lock().take() };
    if let Some(sup) = taken {
        stop_blocking(sup).await.map_err(supervisor_err)?;
    }
    daemon_status(state).await
}

#[tauri::command]
pub async fn daemon_set_external(
    state: tauri::State<'_, DaemonState>,
    url: String,
    token: Option<String>,
) -> Result<DaemonStatus, String> {
    {
        let mut ext = state.external.lock();
        *ext = Some(ExternalDaemon { url: url.clone(), token: token.clone() });
    }
    {
        let mut cfg = state.cfg.lock();
        ensure_named_profile(
            &mut cfg,
            "external",
            DaemonMode::External { url, token },
        );
        let _ = cfg.set_active("external");
        let _ = cfg.save();
    }
    daemon_status(state).await
}

/// `list_daemons` — returns `{ daemons: [...], active: <name|null> }`.
#[tauri::command]
pub async fn list_daemons(
    state: tauri::State<'_, DaemonState>,
) -> Result<serde_json::Value, String> {
    let cfg = state.cfg.lock();
    Ok(serde_json::json!({
        "daemons": cfg.daemons.clone(),
        "active": cfg.active.clone(),
    }))
}

/// `add_daemon` — register an external daemon profile.
#[tauri::command]
pub async fn add_daemon(
    state: tauri::State<'_, DaemonState>,
    name: String,
    url: String,
    token: Option<String>,
) -> Result<(), String> {
    let mut cfg = state.cfg.lock();
    cfg.add_profile(DaemonProfile {
        name,
        mode: DaemonMode::External { url, token },
    })?;
    cfg.save()
        .map_err(|e| format!("save failed: {e}"))
}

/// `remove_daemon` — drop a profile by name. Stops the supervised
/// sidecar if removing the active sidecar profile.
#[tauri::command]
pub async fn remove_daemon(
    state: tauri::State<'_, DaemonState>,
    name: String,
) -> Result<(), String> {
    let mut stopping = None;
    {
        let mut cfg = state.cfg.lock();
        let was_active = cfg.active.as_deref() == Some(&name);
        let removed = cfg.remove_profile(&name);
        if !removed {
            return Err(format!("no profile named '{name}'"));
        }
        cfg.save().map_err(|e| format!("save failed: {e}"))?;
        // If we removed the active profile and it was a sidecar, stop the
        // supervised child. Best-effort.
        if was_active {
            stopping = state.sidecar.lock().take();
            *state.external.lock() = None;
        }
    }
    if let Some(sup) = stopping {
        let _ = stop_blocking(sup).await;
    }
    Ok(())
}

/// `switch_daemon` — make `name` the active profile. For an external
/// profile, seeds the in-memory external slot. For a sidecar profile,
/// the user must still call `daemon_start` to actually spawn it.
#[tauri::command]
pub async fn switch_daemon(
    state: tauri::State<'_, DaemonState>,
    name: String,
) -> Result<DaemonStatus, String> {
    let prev_sidecar;
    {
        let mut cfg = state.cfg.lock();
        cfg.set_active(&name)?;
        // Tear down the previously-active sidecar (if any) — switching
        // away from it should release the port.
        let mode = cfg
            .active_profile()
            .map(|p| p.mode.clone())
            .unwrap_or_default();
        prev_sidecar = state.sidecar.lock().take();
        match mode {
            DaemonMode::External { url, token } => {
                *state.external.lock() = Some(ExternalDaemon { url, token });
            }
            DaemonMode::Sidecar => {
                // Active is now a sidecar; clear the external slot. The
                // user must call daemon_start to actually spawn.
                *state.external.lock() = None;
            }
        }
        cfg.save().map_err(|e| format!("save failed: {e}"))?;
    }
    if let Some(sup) = prev_sidecar {
        let _ = stop_blocking(sup).await;
    }
    daemon_status(state).await
}

/// Endpoint resolution result. `base_url` strips any trailing `/` so callers
/// can append `/run`, `/health`, etc. without double-slashing.
fn resolve_endpoint(state: &DaemonState) -> Option<(String, Option<String>)> {
    if let Some(info) = state.sidecar.lock().as_ref().map(|s| s.info().clone()) {
        return Some((info.url, info.bearer_token));
    }
    state
        .external
        .lock()
        .clone()
        .map(|e| (e.url, e.token))
}

#[tauri::command]
pub async fn run_turn(
    app: tauri::AppHandle,
    state: tauri::State<'_, DaemonState>,
    registry: tauri::State<'_, std::sync::Arc<RunRegistry>>,
    request: RunRequest,
) -> Result<String, String> {
    let (base_url, bearer) = resolve_endpoint(&state)
        .ok_or_else(|| "no daemon configured".to_string())?;
    let registry = std::sync::Arc::clone(&registry);
    let run_id = crate::runtime::spawn_run(app, registry, base_url, bearer, request);
    Ok(run_id)
}

/// Multi-agent orchestrated execution. Same wire format on the SSE side
/// as `run_turn`, but the daemon goes through the multi-agent
/// `Orchestrator` which emits `plan_created` / `worker_started` /
/// `worker_completed` / `budget_progress` events the GUI uses to render
/// the task tree.
#[tauri::command]
pub async fn run_orchestrate(
    app: tauri::AppHandle,
    state: tauri::State<'_, DaemonState>,
    registry: tauri::State<'_, std::sync::Arc<RunRegistry>>,
    request: serde_json::Value,
) -> Result<String, String> {
    let (base_url, bearer) = resolve_endpoint(&state)
        .ok_or_else(|| "no daemon configured".to_string())?;
    let registry = std::sync::Arc::clone(&registry);
    let run_id = crate::runtime::spawn_orchestrate(app, registry, base_url, bearer, request);
    Ok(run_id)
}

#[tauri::command]
pub async fn run_cancel(
    registry: tauri::State<'_, std::sync::Arc<RunRegistry>>,
    run_id: String,
) -> Result<bool, String> {
    Ok(registry.cancel(&run_id))
}

/// `GET /agents` proxy. Returns the JSON array as opaque values so the
/// GUI can iterate on the schema without round-tripping through Rust.
#[tauri::command]
pub async fn list_agents(
    state: tauri::State<'_, DaemonState>,
) -> Result<serde_json::Value, String> {
    fetch_json(&state, "/agents").await
}

/// `GET /recipes` proxy.
#[tauri::command]
pub async fn list_recipes(
    state: tauri::State<'_, DaemonState>,
) -> Result<serde_json::Value, String> {
    fetch_json(&state, "/recipes").await
}

/// Reveal `path` in the OS file manager. On macOS uses `open -R` so the
/// file is selected within Finder; on Linux uses `xdg-open` on the
/// parent directory; on Windows uses `explorer /select,`.
///
/// We deliberately do NOT use the daemon's permissioned filesystem
/// surface here — this is a pure desktop-side capability that opens a
/// path the user already knows about (because the chat showed it).
///
/// Refuses paths containing null bytes; otherwise the OS handles the
/// rest.
#[tauri::command]
pub async fn reveal_in_finder(path: String) -> Result<(), String> {
    if path.contains('\0') {
        return Err("path contains null byte".into());
    }
    let p = std::path::PathBuf::from(&path);
    if !p.exists() {
        return Err(format!("path does not exist: {path}"));
    }

    let status = if cfg!(target_os = "macos") {
        std::process::Command::new("open")
            .arg("-R")
            .arg(&p)
            .status()
    } else if cfg!(target_os = "windows") {
        // /select, requires the path to be passed as a single argument
        // form; the shell-mode invocation handles quoting.
        std::process::Command::new("explorer")
            .arg(format!("/select,{}", p.display()))
            .status()
    } else {
        // Linux/BSD: xdg-open the parent dir. Selecting a specific file
        // inside the file manager is portable-incompatible, so we just
        // open the directory.
        let target = p.parent().unwrap_or(&p);
        std::process::Command::new("xdg-open").arg(target).status()
    };

    match status {
        Ok(s) if s.success() => Ok(()),
        Ok(s) => Err(format!("file manager exited with status {s}")),
        Err(e) => Err(format!("failed to launch file manager: {e}")),
    }
}

/// `GET /evals?limit=N&tag=...` proxy.
#[tauri::command]
pub async fn list_evals(
    state: tauri::State<'_, DaemonState>,
    limit: Option<usize>,
    tag: Option<String>,
) -> Result<serde_json::Value, String> {
    let mut query = String::new();
    if let Some(n) = limit {
        query.push_str(&format!("?limit={n}"));
    }
    if let Some(t) = tag.filter(|s| !s.is_empty()) {
        query.push_str(if query.is_empty() { "?" } else { "&" });
        query.push_str(&format!("tag={}", urlencoding(&t)));
    }
    fetch_json(&state, &format!("/evals{query}")).await
}

/// `GET /evals/{id}` proxy.
#[tauri::command]
pub async fn get_eval(
    state: tauri::State<'_, DaemonState>,
    id: String,
) -> Result<serde_json::Value, String> {
    fetch_json(&state, &format!("/evals/{}", urlencoding(&id))).await
}

/// `GET /provenance` proxy.
#[tauri::command]
pub async fn list_provenance(
    state: tauri::State<'_, DaemonState>,
) -> Result<serde_json::Value, String> {
    fetch_json(&state, "/provenance").await
}

/// `GET /provenance/{id}` proxy.
#[tauri::command]
pub async fn get_provenance_entries(
    state: tauri::State<'_, DaemonState>,
    id: String,
) -> Result<serde_json::Value, String> {
    fetch_json(&state, &format!("/provenance/{}", urlencoding(&id))).await
}

/// `GET /provenance/{id}/verify` proxy.
#[tauri::command]
pub async fn verify_provenance(
    state: tauri::State<'_, DaemonState>,
    id: String,
) -> Result<serde_json::Value, String> {
    fetch_json(&state, &format!("/provenance/{}/verify", urlencoding(&id))).await
}

/// `GET /memory?limit=N` proxy.
#[tauri::command]
pub async fn list_memory(
    state: tauri::State<'_, DaemonState>,
    limit: Option<usize>,
    q: Option<String>,
) -> Result<serde_json::Value, String> {
    let mut query = String::new();
    if let Some(n) = limit {
        query.push_str(&format!("?limit={n}"));
    }
    if let Some(q_s) = q.filter(|s| !s.is_empty()) {
        query.push_str(if query.is_empty() { "?" } else { "&" });
        query.push_str(&format!("q={}", urlencoding(&q_s)));
    }
    fetch_json(&state, &format!("/memory{query}")).await
}

/// `GET /memory/stats` proxy.
#[tauri::command]
pub async fn memory_stats(
    state: tauri::State<'_, DaemonState>,
) -> Result<serde_json::Value, String> {
    fetch_json(&state, "/memory/stats").await
}

/// `GET /sandbox/policies` proxy.
#[tauri::command]
pub async fn list_sandbox_policies(
    state: tauri::State<'_, DaemonState>,
) -> Result<serde_json::Value, String> {
    fetch_json(&state, "/sandbox/policies").await
}

/// `GET /mcp/marketplace` proxy.
#[tauri::command]
pub async fn list_mcp_marketplace(
    state: tauri::State<'_, DaemonState>,
) -> Result<serde_json::Value, String> {
    fetch_json(&state, "/mcp/marketplace").await
}

/// `GET /mcp/installed` proxy.
#[tauri::command]
pub async fn list_mcp_installed(
    state: tauri::State<'_, DaemonState>,
) -> Result<serde_json::Value, String> {
    fetch_json(&state, "/mcp/installed").await
}

/// Install an MCP marketplace entry into the project's `.hone/mcp.json`.
///
/// Writes (or merges) one entry under its `id` as the server name. The
/// `command` and `args` from the marketplace entry are copied verbatim; `env` is not.
/// Refuses to overwrite an existing entry without `force=true`. An existing file that is not
/// valid JSON is never rewritten: the error names the path, line and column (never file text).
///
/// Returns the absolute path of the file written.
#[tauri::command]
pub async fn mcp_install(
    project_root: String,
    entry: serde_json::Value,
    force: Option<bool>,
) -> Result<String, String> {
    let force = force.unwrap_or(false);
    let project_root = std::path::PathBuf::from(project_root);
    if !project_root.is_dir() {
        return Err(format!(
            "project_root is not a directory: {}",
            project_root.display()
        ));
    }
    let id = entry
        .get("id")
        .and_then(|v| v.as_str())
        .ok_or_else(|| "marketplace entry missing 'id'".to_string())?;
    if id.is_empty() || id.contains(['/', '\\', '\0']) {
        return Err(format!("invalid mcp id: {id:?}"));
    }
    let command = entry
        .get("command")
        .and_then(|v| v.as_str())
        .ok_or_else(|| "marketplace entry missing 'command'".to_string())?;
    let args: Vec<String> = entry
        .get("args")
        .and_then(|v| v.as_array())
        .map(|a| {
            a.iter()
                .filter_map(|v| v.as_str().map(String::from))
                .collect()
        })
        .unwrap_or_default();

    let hone_dir = project_root.join(".hone");
    crate::commands::fs::create_dir_all(&hone_dir)
        .map_err(|e| format!("create dir {}: {e}", hone_dir.display()))?;
    let path = hone_dir.join("mcp.json");

    // Read existing config (if any) so we preserve sibling entries.
    let mut root: serde_json::Value = if path.exists() {
        let body = std::fs::read_to_string(&path)
            .map_err(|e| format!("read {}: {e}", path.display()))?;
        if body.trim().is_empty() {
            serde_json::json!({})
        } else {
            serde_json::from_str(&body).map_err(|e| {
                // Not serde's message: it can quote the offending value, e.g. a token.
                let kind = match e.classify() {
                    serde_json::error::Category::Syntax => "syntax error",
                    serde_json::error::Category::Data => "data error",
                    serde_json::error::Category::Eof => "unexpected end of file",
                    serde_json::error::Category::Io => "read error",
                };
                format!(
                    "{} is not valid JSON ({kind} at line {}, column {}); fix or remove it, then try again",
                    path.display(),
                    e.line(),
                    e.column()
                )
            })?
        }
    } else {
        serde_json::json!({})
    };

    let servers = root
        .as_object_mut()
        .ok_or_else(|| "existing mcp.json is not a JSON object".to_string())?
        .entry("mcpServers")
        .or_insert_with(|| serde_json::json!({}));
    let servers_obj = servers
        .as_object_mut()
        .ok_or_else(|| "mcpServers field is not a JSON object".to_string())?;
    if servers_obj.contains_key(id) && !force {
        return Err(format!(
            "mcp.json already has an entry for '{id}' (pass force=true to overwrite)"
        ));
    }
    servers_obj.insert(
        id.to_string(),
        serde_json::json!({
            "command": command,
            "args": args,
        }),
    );

    let written = serde_json::to_string_pretty(&root)
        .map_err(|e| format!("serialise mcp.json: {e}"))?;
    crate::commands::fs::write(&path, written.as_bytes())
        .map_err(|e| format!("write {}: {e}", path.display()))?;
    Ok(path.display().to_string())
}

/// `GET /agents/{name}` proxy.
#[tauri::command]
pub async fn get_agent(
    state: tauri::State<'_, DaemonState>,
    name: String,
) -> Result<serde_json::Value, String> {
    fetch_json(&state, &format!("/agents/{}", urlencoding(&name))).await
}

/// `GET /recipes/{name}` proxy.
#[tauri::command]
pub async fn get_recipe(
    state: tauri::State<'_, DaemonState>,
    name: String,
) -> Result<serde_json::Value, String> {
    fetch_json(&state, &format!("/recipes/{}", urlencoding(&name))).await
}

/// Fork an agent into the project's `.hone/agents/` directory.
///
/// Reconstructs a markdown file (YAML frontmatter + body) from the detail
/// returned by `GET /agents/{name}` so the user can iterate on it locally
/// and have the loader pick it up as a project-source override on next
/// run.
///
/// Inputs:
/// - `project_root`: the project root the GUI is currently scoped to.
///   Resolved client-side because the daemon does not know the GUI's
///   notion of "project."
/// - `agent`: the JSON payload from `GET /agents/{name}` (passed through
///   without re-fetching to avoid a TOCTOU race).
///
/// Refuses to overwrite an existing file unless `force == true`.
#[tauri::command]
pub async fn agent_fork(
    project_root: String,
    agent: serde_json::Value,
    force: Option<bool>,
) -> Result<String, String> {
    let force = force.unwrap_or(false);
    let project_root = std::path::PathBuf::from(project_root);
    if !project_root.is_dir() {
        return Err(format!("project_root is not a directory: {}", project_root.display()));
    }
    let agents_dir = project_root.join(".hone").join("agents");
    crate::commands::fs::create_dir_all(&agents_dir)
        .map_err(|e| format!("create dir {}: {e}", agents_dir.display()))?;

    let name = agent
        .get("name")
        .and_then(|v| v.as_str())
        .ok_or_else(|| "agent payload missing 'name'".to_string())?;
    if name.is_empty() || name.contains(['/', '\\', '\0']) {
        return Err(format!("invalid agent name: {name:?}"));
    }
    let dest = agents_dir.join(format!("{name}.md"));
    if dest.exists() && !force {
        return Err(format!(
            "agent already exists at {} (pass force=true to overwrite)",
            dest.display()
        ));
    }

    let markdown = build_agent_markdown(&agent)?;
    crate::commands::fs::write(&dest, markdown.as_bytes())
        .map_err(|e| format!("write {}: {e}", dest.display()))?;
    Ok(dest.display().to_string())
}

/// Reconstruct an agent's on-disk markdown form from the detail JSON.
/// Schema mirrors `hone_core::agent_def::AgentDef::from_markdown`.
fn build_agent_markdown(agent: &serde_json::Value) -> Result<String, String> {
    let mut frontmatter = serde_json::Map::new();
    for key in ["name", "description", "model", "tools", "sub_agents"] {
        if let Some(v) = agent.get(key) {
            frontmatter.insert(key.to_string(), v.clone());
        }
    }
    let yaml = serde_yaml_to_string(&serde_json::Value::Object(frontmatter))?;
    let body = agent
        .get("system_prompt")
        .and_then(|v| v.as_str())
        .unwrap_or("");
    Ok(format!("---\n{yaml}---\n{body}"))
}

/// Tiny serde_json::Value → YAML helper. We avoid pulling in serde_yaml
/// directly here to keep the Tauri shell's dep graph minimal.
fn serde_yaml_to_string(value: &serde_json::Value) -> Result<String, String> {
    let mut out = String::new();
    if let serde_json::Value::Object(map) = value {
        for (k, v) in map {
            match v {
                serde_json::Value::String(s) => {
                    // Quote strings with special chars; otherwise leave bare.
                    if needs_yaml_quoting(s) {
                        out.push_str(&format!("{k}: {}\n", yaml_quote(s)));
                    } else {
                        out.push_str(&format!("{k}: {s}\n"));
                    }
                }
                serde_json::Value::Bool(b) => out.push_str(&format!("{k}: {b}\n")),
                serde_json::Value::Number(n) => out.push_str(&format!("{k}: {n}\n")),
                serde_json::Value::Array(arr) => {
                    out.push_str(&format!("{k}:\n"));
                    for item in arr {
                        if let Some(s) = item.as_str() {
                            if needs_yaml_quoting(s) {
                                out.push_str(&format!("  - {}\n", yaml_quote(s)));
                            } else {
                                out.push_str(&format!("  - {s}\n"));
                            }
                        } else {
                            return Err(format!("unsupported array item: {item}"));
                        }
                    }
                }
                serde_json::Value::Null => {}
                _ => return Err(format!("unsupported YAML value at {k}: {v}")),
            }
        }
        Ok(out)
    } else {
        Err("expected JSON object for YAML serialisation".to_string())
    }
}

fn needs_yaml_quoting(s: &str) -> bool {
    s.is_empty()
        || s.contains(['"', '\'', ':', '#', '\n', '\r', '\t'])
        || s.starts_with(['-', '?', '!', '&', '*', '@', '`'])
        || matches!(s, "true" | "false" | "null" | "yes" | "no")
}

fn yaml_quote(s: &str) -> String {
    // Double-quoted form with backslash escapes for `\` and `"`.
    let escaped = s.replace('\\', "\\\\").replace('"', "\\\"");
    format!("\"{escaped}\"")
}

fn urlencoding(s: &str) -> String {
    // Tiny inline encoder — the agent/recipe names we route through come
    // from a controlled loader, but we still escape `/` and ` ` to be safe.
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(b as char)
            }
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

/// Tiny in-house FS helpers wrapped behind a module so test code can stub
/// them out if we ever need to. Today they're just `std::fs` shims.
pub(crate) mod fs {
    use std::path::Path;

    pub fn create_dir_all(p: &Path) -> std::io::Result<()> {
        std::fs::create_dir_all(p)
    }

    pub fn write(p: &Path, contents: &[u8]) -> std::io::Result<()> {
        std::fs::write(p, contents)
    }
}

async fn fetch_json(state: &DaemonState, path: &str) -> Result<serde_json::Value, String> {
    let (base_url, bearer) = resolve_endpoint(state)
        .ok_or_else(|| "no daemon configured".to_string())?;
    let url = format!("{}{}", base_url.trim_end_matches('/'), path);
    let client = reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(5))
        .build()
        .map_err(|e| e.to_string())?;
    let mut req = client.get(&url);
    if let Some(t) = bearer {
        req = req.bearer_auth(t);
    }
    let resp = req.send().await.map_err(|e| e.to_string())?;
    let status = resp.status();
    if !status.is_success() {
        let body = resp.text().await.unwrap_or_default();
        return Err(format!("{path} failed: {status} {body}"));
    }
    resp.json::<serde_json::Value>()
        .await
        .map_err(|e| e.to_string())
}

/// Forwards a `StepAction` to the in-flight daemon-side run identified by
/// `run_id`. The action JSON shape matches `hone_proto::StepAction`'s
/// `serde` representation (e.g. `"Proceed"`, `{"ApproveAlways":"shell"}`).
#[tauri::command]
pub async fn run_step(
    state: tauri::State<'_, DaemonState>,
    run_id: String,
    action: serde_json::Value,
) -> Result<String, String> {
    let (base_url, bearer) = resolve_endpoint(&state)
        .ok_or_else(|| "no daemon configured".to_string())?;
    let url = format!("{}/run/{}/step", base_url.trim_end_matches('/'), run_id);
    let client = reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(5))
        .build()
        .map_err(|e| e.to_string())?;
    let mut req = client.post(&url).json(&action);
    if let Some(t) = bearer {
        req = req.bearer_auth(t);
    }
    let resp = req.send().await.map_err(|e| e.to_string())?;
    let status = resp.status();
    if !status.is_success() {
        let body = resp.text().await.unwrap_or_default();
        return Err(format!("step failed: {status} {body}"));
    }
    Ok(status.as_u16().to_string())
}

async fn http_health(base_url: &str, token: Option<&str>) -> bool {
    let url = format!("{}/health", base_url.trim_end_matches('/'));
    let client = match reqwest::Client::builder()
        .timeout(Duration::from_millis(750))
        .build()
    {
        Ok(c) => c,
        Err(_) => return false,
    };
    let mut req = client.get(&url);
    if let Some(t) = token {
        req = req.bearer_auth(t);
    }
    matches!(req.send().await, Ok(r) if r.status().is_success())
}

fn supervisor_err(e: SupervisorError) -> String {
    e.to_string()
}

#[cfg(test)]
#[allow(clippy::expect_used, clippy::unwrap_used, clippy::panic)]
mod tests {
    use super::*;

    #[test]
    fn url_encoding_passes_alphanumerics_and_escapes_specials() {
        assert_eq!(urlencoding("simple-name_v1"), "simple-name_v1");
        assert_eq!(urlencoding("has space"), "has%20space");
        assert_eq!(urlencoding("a/b"), "a%2Fb");
    }

    #[test]
    fn yaml_quoting_recognises_special_chars() {
        assert!(needs_yaml_quoting(""));
        assert!(needs_yaml_quoting("has: colon"));
        assert!(needs_yaml_quoting("has\nnewline"));
        assert!(needs_yaml_quoting("- starts with dash"));
        assert!(!needs_yaml_quoting("simple-string"));
        assert!(!needs_yaml_quoting("alphanumeric123"));
    }

    #[test]
    fn build_agent_markdown_round_trips_via_hone_core_loader() {
        // We can't call the real loader here without a lot of crate plumbing;
        // instead check the wire-shape contract we hand to disk.
        let agent = serde_json::json!({
            "name": "researcher",
            "description": "researches things",
            "model": "sonnet",
            "tools": ["Read", "Grep"],
            "sub_agents": [],
            "system_prompt": "You are a researcher. Be terse.\n",
        });
        let md = build_agent_markdown(&agent).expect("md");
        assert!(md.starts_with("---\n"));
        assert!(md.contains("name: researcher"));
        assert!(md.contains("model: sonnet"));
        assert!(md.contains("- Read"));
        assert!(md.contains("- Grep"));
        assert!(md.contains("\n---\nYou are a researcher. Be terse.\n"));
    }

    #[tokio::test]
    async fn agent_fork_writes_file_under_project_root() {
        let tmp = tempfile::tempdir().expect("tmp");
        let agent = serde_json::json!({
            "name": "mybot",
            "description": "test bot",
            "model": "sonnet",
            "tools": ["Read"],
            "sub_agents": [],
            "system_prompt": "Be helpful.",
        });
        let path = agent_fork(
            tmp.path().display().to_string(),
            agent,
            None,
        )
        .await
        .expect("fork ok");
        assert!(path.ends_with(".hone/agents/mybot.md"), "unexpected path: {path}");
        let written = std::fs::read_to_string(&path).expect("read back");
        assert!(written.contains("name: mybot"));
        assert!(written.contains("\nBe helpful."));
    }

    #[tokio::test]
    async fn agent_fork_refuses_to_overwrite_without_force() {
        let tmp = tempfile::tempdir().expect("tmp");
        let agent = serde_json::json!({
            "name": "mybot",
            "description": "test bot",
            "model": "sonnet",
            "tools": [],
            "sub_agents": [],
            "system_prompt": "v1",
        });
        let _ = agent_fork(tmp.path().display().to_string(), agent.clone(), None)
            .await
            .expect("first fork ok");
        let err = agent_fork(tmp.path().display().to_string(), agent.clone(), None)
            .await
            .expect_err("second fork must fail without force");
        assert!(err.contains("already exists"), "unexpected error: {err}");
        // Now with force, it succeeds.
        let _ = agent_fork(tmp.path().display().to_string(), agent, Some(true))
            .await
            .expect("force overwrite");
    }

    #[tokio::test]
    async fn mcp_install_writes_entry_under_id() {
        let tmp = tempfile::tempdir().expect("tmp");
        let entry = serde_json::json!({
            "id": "filesystem",
            "name": "Filesystem",
            "command": "npx",
            "args": ["-y", "@modelcontextprotocol/server-filesystem", "/tmp"],
        });
        let path = mcp_install(tmp.path().display().to_string(), entry, None)
            .await
            .expect("install ok");
        assert!(path.ends_with(".hone/mcp.json"), "unexpected path: {path}");
        let text = std::fs::read_to_string(&path).expect("read back");
        let parsed: serde_json::Value = serde_json::from_str(&text).expect("valid json");
        let server = parsed
            .get("mcpServers")
            .and_then(|s| s.get("filesystem"))
            .expect("filesystem server present");
        assert_eq!(server.get("command").and_then(|v| v.as_str()), Some("npx"));
    }

    #[tokio::test]
    async fn mcp_install_preserves_sibling_entries() {
        let tmp = tempfile::tempdir().expect("tmp");
        let hone_dir = tmp.path().join(".hone");
        std::fs::create_dir(&hone_dir).expect("mkdir");
        let existing = r#"{
            "mcpServers": {
                "git": {"command": "npx", "args": ["-y", "@modelcontextprotocol/server-git"]}
            }
        }"#;
        std::fs::write(hone_dir.join("mcp.json"), existing).expect("seed");

        let entry = serde_json::json!({
            "id": "fs",
            "command": "npx",
            "args": [],
        });
        let _ = mcp_install(tmp.path().display().to_string(), entry, None)
            .await
            .expect("install ok");

        let text = std::fs::read_to_string(hone_dir.join("mcp.json")).expect("read");
        let parsed: serde_json::Value = serde_json::from_str(&text).expect("valid json");
        let servers = parsed.get("mcpServers").expect("mcpServers");
        assert!(servers.get("git").is_some(), "existing entry preserved");
        assert!(servers.get("fs").is_some(), "new entry added");
    }

    #[tokio::test]
    async fn mcp_install_refuses_to_overwrite_without_force() {
        let tmp = tempfile::tempdir().expect("tmp");
        let entry = serde_json::json!({
            "id": "filesystem",
            "command": "npx",
            "args": [],
        });
        let _ = mcp_install(tmp.path().display().to_string(), entry.clone(), None)
            .await
            .expect("first install");
        let err = mcp_install(tmp.path().display().to_string(), entry.clone(), None)
            .await
            .expect_err("second must fail");
        assert!(err.contains("already has an entry"), "unexpected: {err}");
        let _ = mcp_install(tmp.path().display().to_string(), entry, Some(true))
            .await
            .expect("force overwrite");
    }

    #[tokio::test]
    async fn mcp_install_rejects_invalid_id() {
        let tmp = tempfile::tempdir().expect("tmp");
        let entry = serde_json::json!({
            "id": "evil/../escape",
            "command": "npx",
            "args": [],
        });
        let err = mcp_install(tmp.path().display().to_string(), entry, None)
            .await
            .expect_err("must reject path-traversal");
        assert!(err.contains("invalid mcp id"), "unexpected: {err}");
    }

    #[tokio::test]
    async fn agent_fork_rejects_invalid_names() {
        let tmp = tempfile::tempdir().expect("tmp");
        let agent = serde_json::json!({
            "name": "evil/../escape",
            "description": "x",
            "model": "sonnet",
            "tools": [],
            "sub_agents": [],
            "system_prompt": "",
        });
        let err = agent_fork(tmp.path().display().to_string(), agent, None)
            .await
            .expect_err("must reject path-traversal name");
        assert!(err.contains("invalid agent name"), "unexpected: {err}");
    }

    #[test]
    fn daemon_state_new_with_external_active_profile_seeds_external_field() {
        let mut cfg = DesktopConfig::default();
        cfg.add_profile(DaemonProfile {
            name: "team-vm".into(),
            mode: DaemonMode::External {
                url: "http://10.0.0.5:3117".into(),
                token: Some("t0k".into()),
            },
        })
        .expect("add");
        let state = DaemonState::new(cfg);
        let ext = state.external.lock().clone().expect("should be seeded");
        assert_eq!(ext.url, "http://10.0.0.5:3117");
        assert_eq!(ext.token.as_deref(), Some("t0k"));
        assert!(state.sidecar.lock().is_none());
    }

    #[test]
    fn daemon_state_new_with_sidecar_active_profile_leaves_external_empty() {
        let mut cfg = DesktopConfig::default();
        cfg.add_profile(DaemonProfile {
            name: LEGACY_SIDECAR_NAME.into(),
            mode: DaemonMode::Sidecar,
        })
        .expect("add");
        let state = DaemonState::new(cfg);
        assert!(state.external.lock().is_none());
    }

    #[tokio::test]
    async fn reveal_in_finder_rejects_null_byte_in_path() {
        let err = reveal_in_finder("a\0b".to_string()).await.expect_err("must reject");
        assert!(err.contains("null byte"), "unexpected: {err}");
    }

    #[tokio::test]
    async fn reveal_in_finder_rejects_nonexistent_path() {
        let err = reveal_in_finder("/definitely/not/a/real/path/xyzzy".to_string())
            .await
            .expect_err("must reject");
        assert!(err.contains("does not exist"), "unexpected: {err}");
    }

    #[test]
    fn ensure_named_profile_inserts_or_updates() {
        let mut cfg = DesktopConfig::default();
        ensure_named_profile(&mut cfg, "p1", DaemonMode::Sidecar);
        assert_eq!(cfg.daemons.len(), 1);
        // Upsert: same name, different mode → in-place update, no dup.
        ensure_named_profile(
            &mut cfg,
            "p1",
            DaemonMode::External {
                url: "http://x".into(),
                token: None,
            },
        );
        assert_eq!(cfg.daemons.len(), 1);
        assert!(matches!(cfg.daemons[0].mode, DaemonMode::External { .. }));
    }
}

#[cfg(all(test, unix))]
#[allow(clippy::expect_used, clippy::unwrap_used, clippy::panic)]
mod autostart_tests {
    //! A3/A4 of `docs/plans/desktop-sidecar-autostart-spec.md` on `DaemonState`.
    //!
    //! API required (in this file, plain functions so no `tauri::State` is
    //! needed; the Tauri commands call them):
    //!
    //! ```ignore
    //! #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    //! pub enum StartOutcome { Started, AlreadyRunning }
    //!
    //! /// What `daemon_start` does, minus the profile bookkeeping: with a sidecar
    //! /// already in `state.sidecar` start nothing (`AlreadyRunning`); otherwise
    //! /// `SidecarSupervisor::start(honed_path, env, health_timeout)` and store
    //! /// it (`Started`). The slot stays locked meanwhile, so two callers never
    //! /// start two. On failure the slot stays empty and nothing is left running.
    //! /// It does NOT write `desktop.json` (the command does that after).
    //! pub fn start_sidecar(state: &DaemonState, honed_path: Option<PathBuf>,
    //!     health_timeout: Duration) -> Result<StartOutcome, SupervisorError>;
    //!
    //! /// The launch hook behind a `daemon_boot(saved_mode)` command:
    //! /// `should_autostart(saved_mode, &state.cfg)`? then `start_sidecar`
    //! /// (`Some(outcome)`), else start nothing (`None`).
    //! pub fn boot_sidecar_if_wanted(state: &DaemonState, saved_mode: Option<&str>,
    //!     honed_path: Option<PathBuf>, health_timeout: Duration)
    //!     -> Result<Option<StartOutcome>, SupervisorError>;
    //! ```
    use super::*;
    use std::os::unix::fs::PermissionsExt;
    use std::path::{Path, PathBuf};
    use std::process::Stdio;

    static SERIAL: std::sync::Mutex<()> = std::sync::Mutex::new(());

    fn serial() -> std::sync::MutexGuard<'static, ()> {
        SERIAL.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// Records its pid in `pid`, appends a line to `starts` per launch, and
    /// answers every GET with 200 on the port in argv[1].
    const HEALTHY: &str = r#"#!/usr/bin/env python3
import http.server, os, sys
d = os.path.dirname(os.path.abspath(__file__))
open(os.path.join(d, "pid"), "w").write(str(os.getpid()))
open(os.path.join(d, "starts"), "a").write("x\n")
class H(http.server.BaseHTTPRequestHandler):
    def do_GET(self):
        self.send_response(200); self.end_headers(); self.wfile.write(b"ok")
    def log_message(self, *a): pass
http.server.HTTPServer(("127.0.0.1", int(sys.argv[1])), H).serve_forever()
"#;

    /// Never answers /health.
    const HANGING: &str =
        "#!/bin/sh\necho $$ > \"$(dirname \"$0\")/pid\"\necho x >> \"$(dirname \"$0\")/starts\"\nexec sleep 300\n";

    fn script(dir: &Path, body: &str) -> PathBuf {
        let path = dir.join("honed");
        std::fs::write(&path, body).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
        path
    }

    fn starts(dir: &Path) -> usize {
        std::fs::read_to_string(dir.join("starts"))
            .map(|s| s.lines().count())
            .unwrap_or(0)
    }

    fn alive(pid: &str) -> bool {
        let out = std::process::Command::new("ps")
            .args(["-o", "stat=", "-p", pid])
            .output()
            .unwrap();
        let stat = String::from_utf8_lossy(&out.stdout).trim().to_owned();
        !stat.is_empty() && !stat.starts_with('Z')
    }

    /// Stops the managed sidecar and SIGKILLs the recorded pid on drop.
    struct Cleanup<'a>(&'a DaemonState, PathBuf);

    impl Drop for Cleanup<'_> {
        fn drop(&mut self) {
            if let Some(sup) = self.0.sidecar.lock().take() {
                let _ = sup.shutdown();
            }
            if let Ok(pid) = std::fs::read_to_string(self.1.join("pid")) {
                let _ = std::process::Command::new("kill")
                    .args(["-9", pid.trim()])
                    .stderr(Stdio::null())
                    .status();
            }
        }
    }

    fn external_cfg() -> DesktopConfig {
        let mut cfg = DesktopConfig::default();
        cfg.add_profile(DaemonProfile {
            name: "team".into(),
            mode: DaemonMode::External {
                url: "http://10.0.0.5:3117".into(),
                token: None,
            },
        })
        .unwrap();
        cfg
    }

    const HEALTH: Duration = Duration::from_secs(10);

    #[test]
    fn test_a3_failed_start_should_leave_the_slot_empty_and_no_process_running() {
        let _s = serial();
        let dir = tempfile::tempdir().unwrap();
        let state = DaemonState::new(DesktopConfig::default());
        let _c = Cleanup(&state, dir.path().to_path_buf());
        let honed = script(dir.path(), HANGING);

        let err = start_sidecar(&state, Some(honed), Duration::from_millis(600))
            .err()
            .expect("never healthy: the start fails");

        assert!(err.to_string().contains("did not become healthy"), "got: {err}");
        assert!(state.sidecar.lock().is_none(), "nothing is stored");
        let pid = std::fs::read_to_string(dir.path().join("pid")).unwrap();
        assert!(!alive(pid.trim()), "the failed honed is still running");
    }

    #[test]
    fn test_a4_second_start_should_not_start_another_sidecar() {
        let _s = serial();
        let dir = tempfile::tempdir().unwrap();
        let state = DaemonState::new(DesktopConfig::default());
        let _c = Cleanup(&state, dir.path().to_path_buf());
        let honed = script(dir.path(), HEALTHY);

        let first = start_sidecar(&state, Some(honed.clone()), HEALTH).unwrap();
        let second = start_sidecar(&state, Some(honed), HEALTH).unwrap();

        assert_eq!(first, StartOutcome::Started);
        assert_eq!(second, StartOutcome::AlreadyRunning);
        assert_eq!(starts(dir.path()), 1, "honed was launched once");
        assert!(state.sidecar.lock().is_some());
    }

    #[test]
    fn test_a4_two_simultaneous_starts_should_launch_exactly_one_honed() {
        let _s = serial();
        let dir = tempfile::tempdir().unwrap();
        let state = DaemonState::new(DesktopConfig::default());
        let _c = Cleanup(&state, dir.path().to_path_buf());
        let honed = script(dir.path(), HEALTHY);

        let outcomes: Vec<StartOutcome> = std::thread::scope(|sc| {
            let a = sc.spawn(|| start_sidecar(&state, Some(honed.clone()), HEALTH).unwrap());
            let b = sc.spawn(|| start_sidecar(&state, Some(honed.clone()), HEALTH).unwrap());
            vec![a.join().unwrap(), b.join().unwrap()]
        });

        assert_eq!(starts(dir.path()), 1);
        assert_eq!(
            outcomes.iter().filter(|o| **o == StartOutcome::Started).count(),
            1,
            "{outcomes:?}"
        );
    }

    #[test]
    fn test_a1_boot_with_saved_sidecar_mode_should_start_once_and_only_once() {
        let _s = serial();
        let dir = tempfile::tempdir().unwrap();
        let state = DaemonState::new(DesktopConfig::default());
        let _c = Cleanup(&state, dir.path().to_path_buf());
        let honed = script(dir.path(), HEALTHY);

        let first =
            boot_sidecar_if_wanted(&state, Some("sidecar"), Some(honed.clone()), HEALTH).unwrap();
        let second =
            boot_sidecar_if_wanted(&state, Some("sidecar"), Some(honed), HEALTH).unwrap();

        assert_eq!(first, Some(StartOutcome::Started));
        assert_eq!(second, Some(StartOutcome::AlreadyRunning));
        assert_eq!(starts(dir.path()), 1);
        assert!(state.sidecar.lock().is_some(), "the daemon is managed now");
    }

    #[test]
    fn test_a1_boot_with_an_active_sidecar_profile_should_start_without_a_saved_mode() {
        let _s = serial();
        let dir = tempfile::tempdir().unwrap();
        let mut cfg = DesktopConfig::default();
        cfg.add_profile(DaemonProfile {
            name: LEGACY_SIDECAR_NAME.into(),
            mode: DaemonMode::Sidecar,
        })
        .unwrap();
        let state = DaemonState::new(cfg);
        let _c = Cleanup(&state, dir.path().to_path_buf());
        let honed = script(dir.path(), HEALTHY);

        let out = boot_sidecar_if_wanted(&state, None, Some(honed), HEALTH).unwrap();

        assert_eq!(out, Some(StartOutcome::Started));
    }

    #[test]
    fn test_a4_boot_with_an_external_profile_active_should_start_nothing() {
        let _s = serial();
        let dir = tempfile::tempdir().unwrap();
        let state = DaemonState::new(external_cfg());
        let _c = Cleanup(&state, dir.path().to_path_buf());
        let honed = script(dir.path(), HEALTHY);

        let out = boot_sidecar_if_wanted(&state, Some("sidecar"), Some(honed), HEALTH).unwrap();

        assert_eq!(out, None);
        assert_eq!(starts(dir.path()), 0, "no honed was launched");
        assert!(state.sidecar.lock().is_none());
    }

    #[test]
    fn test_a4_boot_with_no_saved_choice_should_start_nothing() {
        let _s = serial();
        let dir = tempfile::tempdir().unwrap();
        let state = DaemonState::new(DesktopConfig::default());
        let _c = Cleanup(&state, dir.path().to_path_buf());
        let honed = script(dir.path(), HEALTHY);

        let out = boot_sidecar_if_wanted(&state, None, Some(honed), HEALTH).unwrap();

        assert_eq!(out, None);
        assert_eq!(starts(dir.path()), 0);
    }

    #[test]
    fn test_a2_boot_that_fails_should_return_the_reason_and_leave_nothing() {
        let _s = serial();
        let dir = tempfile::tempdir().unwrap();
        let state = DaemonState::new(DesktopConfig::default());
        let _c = Cleanup(&state, dir.path().to_path_buf());
        let honed = script(dir.path(), "#!/bin/sh\necho 'no key' >&2\nexit 3\n");

        let err = boot_sidecar_if_wanted(&state, Some("sidecar"), Some(honed), HEALTH)
            .err()
            .expect("a honed that exits 3 fails the boot")
            .to_string();

        assert!(err.contains("exit status: 3"), "got: {err}");
        assert!(err.contains("no key"), "got: {err}");
        assert!(state.sidecar.lock().is_none());
    }

    // ---- A6: starting works from inside a tokio runtime ----------------------------
    //
    // `daemon_start` / `daemon_boot` are `async fn`s, so they run on Tauri's tokio
    // runtime, where `reqwest::blocking` panics. API required (in this file; the
    // commands use these instead of the sync helpers):
    //
    // ```ignore
    // pub async fn start_sidecar_async(state: &DaemonState, honed_path: Option<PathBuf>,
    //     health_timeout: Duration) -> Result<StartOutcome, SupervisorError>;
    // pub async fn boot_sidecar_if_wanted_async(state: &DaemonState, saved_mode: Option<&str>,
    //     honed_path: Option<PathBuf>, health_timeout: Duration)
    //     -> Result<Option<StartOutcome>, SupervisorError>;
    // ```
    // Same results as the sync helpers. They must not panic inside a runtime and
    // must not hold a runtime worker for the health wait (the blocking work runs
    // on a blocking thread, or the wait is async). The returned futures are
    // `Send` (they are awaited in `tokio::spawn`ed tasks), and `&DaemonState`
    // need not be `'static` (a Tauri command only has `State<'_, DaemonState>`),
    // so clone what the blocking part needs (`state.sidecar` is an `Arc`, the
    // config can be snapshotted).

    /// Like `HEALTHY`, but answers /health only after 0.6 s, so the health wait
    /// really spans a while.
    const SLOW_HEALTHY: &str = r#"#!/usr/bin/env python3
import http.server, os, sys, time
d = os.path.dirname(os.path.abspath(__file__))
open(os.path.join(d, "pid"), "w").write(str(os.getpid()))
open(os.path.join(d, "starts"), "a").write("x\n")
time.sleep(0.6)
class H(http.server.BaseHTTPRequestHandler):
    def do_GET(self):
        self.send_response(200); self.end_headers(); self.wfile.write(b"ok")
    def log_message(self, *a): pass
http.server.HTTPServer(("127.0.0.1", int(sys.argv[1])), H).serve_forever()
"#;

    fn runtime(workers: usize) -> tokio::runtime::Runtime {
        tokio::runtime::Builder::new_multi_thread()
            .worker_threads(workers)
            .enable_all()
            .build()
            .unwrap()
    }

    /// Runs `fut` as a spawned task (as Tauri runs a command); a panic inside it
    /// comes back as the failure message instead of aborting the test run.
    fn in_task<T: Send + 'static>(
        rt: &tokio::runtime::Runtime,
        fut: impl std::future::Future<Output = T> + Send + 'static,
    ) -> Result<T, String> {
        rt.block_on(async {
            tokio::time::timeout(Duration::from_secs(30), tokio::spawn(fut))
                .await
                .map_err(|_| "the start hung (30 s)".to_string())?
                .map_err(|e| {
                    if e.is_panic() {
                        let p = e.into_panic();
                        let msg = p
                            .downcast_ref::<String>()
                            .cloned()
                            .or_else(|| p.downcast_ref::<&str>().map(|s| (*s).to_string()))
                            .unwrap_or_default();
                        format!("the start PANICKED inside the runtime: {msg}")
                    } else {
                        "the task was cancelled".to_string()
                    }
                })
        })
    }

    #[test]
    fn test_a6_start_sidecar_should_work_from_a_task_on_a_tokio_runtime() {
        let _s = serial();
        let dir = tempfile::tempdir().unwrap();
        let state = std::sync::Arc::new(DaemonState::new(DesktopConfig::default()));
        let _c = Cleanup(&state, dir.path().to_path_buf());
        let honed = script(dir.path(), HEALTHY);
        let rt = runtime(2);

        let st = state.clone();
        let out = in_task(&rt, async move {
            start_sidecar_async(&st, Some(honed), HEALTH).await
        })
        .unwrap_or_else(|e| panic!("{e}"));

        assert_eq!(out.unwrap(), StartOutcome::Started);
        assert!(state.sidecar.lock().is_some());
        assert_eq!(starts(dir.path()), 1);
    }

    #[test]
    fn test_a6_boot_should_work_from_a_task_on_a_tokio_runtime() {
        let _s = serial();
        let dir = tempfile::tempdir().unwrap();
        let state = std::sync::Arc::new(DaemonState::new(DesktopConfig::default()));
        let _c = Cleanup(&state, dir.path().to_path_buf());
        let honed = script(dir.path(), HEALTHY);
        let rt = runtime(2);

        let st = state.clone();
        let out = in_task(&rt, async move {
            boot_sidecar_if_wanted_async(&st, Some("sidecar"), Some(honed), HEALTH).await
        })
        .unwrap_or_else(|e| panic!("{e}"));

        assert_eq!(out.unwrap(), Some(StartOutcome::Started));
        assert!(state.sidecar.lock().is_some());
    }

    #[test]
    fn test_a6_boot_with_nothing_wanted_should_return_none_from_a_runtime_too() {
        let _s = serial();
        let dir = tempfile::tempdir().unwrap();
        let state = std::sync::Arc::new(DaemonState::new(DesktopConfig::default()));
        let _c = Cleanup(&state, dir.path().to_path_buf());
        let honed = script(dir.path(), HEALTHY);
        let rt = runtime(2);

        let st = state.clone();
        let out = in_task(&rt, async move {
            boot_sidecar_if_wanted_async(&st, None, Some(honed), HEALTH).await
        })
        .unwrap_or_else(|e| panic!("{e}"));

        assert_eq!(out.unwrap(), None);
        assert_eq!(starts(dir.path()), 0);
    }

    #[test]
    fn test_a6_a_failed_start_should_return_its_reason_from_a_runtime_too() {
        let _s = serial();
        let dir = tempfile::tempdir().unwrap();
        let state = std::sync::Arc::new(DaemonState::new(DesktopConfig::default()));
        let _c = Cleanup(&state, dir.path().to_path_buf());
        let honed = script(dir.path(), "#!/bin/sh\necho 'no key' >&2\nexit 3\n");
        let rt = runtime(2);

        let st = state.clone();
        let out = in_task(&rt, async move {
            start_sidecar_async(&st, Some(honed), HEALTH).await
        })
        .unwrap_or_else(|e| panic!("{e}"));

        let err = out.err().expect("a honed that exits 3 fails").to_string();
        assert!(err.contains("exit status: 3") && err.contains("no key"), "got: {err}");
        assert!(state.sidecar.lock().is_none());
    }

    #[test]
    fn test_a6_start_should_not_hold_the_only_runtime_worker_during_the_health_wait() {
        let _s = serial();
        let dir = tempfile::tempdir().unwrap();
        let state = std::sync::Arc::new(DaemonState::new(DesktopConfig::default()));
        let _c = Cleanup(&state, dir.path().to_path_buf());
        let honed = script(dir.path(), SLOW_HEALTHY);
        let rt = runtime(1); // one worker: a blocked worker stops every other task

        let ticks = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let t = ticks.clone();
        let st = state.clone();
        let out = in_task(&rt, async move {
            let ticker = tokio::spawn(async move {
                loop {
                    tokio::time::sleep(Duration::from_millis(10)).await;
                    t.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                }
            });
            let r = start_sidecar_async(&st, Some(honed), HEALTH).await;
            ticker.abort();
            r
        })
        .unwrap_or_else(|e| panic!("{e}"));

        assert_eq!(out.unwrap(), StartOutcome::Started);
        let n = ticks.load(std::sync::atomic::Ordering::SeqCst);
        // The wait lasted >= 0.6 s: about 60 ticks if the runtime stayed free.
        assert!(n >= 20, "other tasks ran only {n} times during the health wait");
    }

    // ---- A8: dropping the state stops its sidecar -------------------------------

    /// SIGKILLs the pid recorded in `<dir>/pid` on drop (the state itself is
    /// dropped by the test, so `Cleanup` cannot borrow it).
    struct KillPid(PathBuf);

    impl Drop for KillPid {
        fn drop(&mut self) {
            if let Ok(pid) = std::fs::read_to_string(self.0.join("pid")) {
                let _ = std::process::Command::new("kill")
                    .args(["-9", pid.trim()])
                    .stderr(Stdio::null())
                    .status();
            }
        }
    }

    #[test]
    fn test_a8_dropping_the_state_should_stop_the_managed_sidecar() {
        let _s = serial();
        let dir = tempfile::tempdir().unwrap();
        let _k = KillPid(dir.path().to_path_buf());
        let state = DaemonState::new(DesktopConfig::default());
        let honed = script(dir.path(), HEALTHY);
        start_sidecar(&state, Some(honed), HEALTH).unwrap();
        let pid = std::fs::read_to_string(dir.path().join("pid"))
            .unwrap()
            .trim()
            .to_owned();
        assert!(alive(&pid));

        drop(state);

        let deadline = std::time::Instant::now() + Duration::from_secs(2);
        while alive(&pid) && std::time::Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(20));
        }
        assert!(!alive(&pid), "the sidecar outlived the app state");
    }

    // ---- G4: Start revives a crashed daemon -----------------------------------------

    /// Starts the healthy fake, kills it from outside and waits until the
    /// supervisor in the slot sees the exit. Returns the dead pid.
    fn crash_the_sidecar(state: &DaemonState, dir: &Path) -> String {
        let pid = std::fs::read_to_string(dir.join("pid"))
            .unwrap()
            .trim()
            .to_owned();
        let _ = std::process::Command::new("kill").args(["-9", &pid]).status();
        let deadline = std::time::Instant::now() + Duration::from_secs(3);
        loop {
            let alive = state.sidecar.lock().as_mut().is_some_and(|s| s.is_alive());
            if !alive {
                return pid;
            }
            assert!(std::time::Instant::now() < deadline, "the killed child never ended");
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    fn revived(state: &DaemonState, dir: &Path, dead_pid: &str) {
        assert_eq!(starts(dir), 2, "a second honed was launched");
        let new_pid = std::fs::read_to_string(dir.join("pid")).unwrap();
        assert_ne!(new_pid.trim(), dead_pid);
        assert!(alive(new_pid.trim()), "the new honed is running");
        let info_pid = state.sidecar.lock().as_ref().map(|s| s.info().pid.to_string());
        assert_eq!(info_pid.as_deref(), Some(new_pid.trim()), "the slot holds the new one");
    }

    #[test]
    fn test_g4_start_should_replace_a_supervisor_whose_honed_crashed() {
        let _s = serial();
        let dir = tempfile::tempdir().unwrap();
        let state = DaemonState::new(DesktopConfig::default());
        let _c = Cleanup(&state, dir.path().to_path_buf());
        let honed = script(dir.path(), HEALTHY);
        assert_eq!(
            start_sidecar(&state, Some(honed.clone()), HEALTH).unwrap(),
            StartOutcome::Started
        );
        let dead = crash_the_sidecar(&state, dir.path());

        let out = start_sidecar(&state, Some(honed), HEALTH).unwrap();

        assert_eq!(out, StartOutcome::Started, "not AlreadyRunning for a dead honed");
        revived(&state, dir.path(), &dead);
    }

    #[test]
    fn test_g4_async_start_should_replace_a_supervisor_whose_honed_crashed() {
        let _s = serial();
        let dir = tempfile::tempdir().unwrap();
        let state = std::sync::Arc::new(DaemonState::new(DesktopConfig::default()));
        let _c = Cleanup(&state, dir.path().to_path_buf());
        let honed = script(dir.path(), HEALTHY);
        start_sidecar(&state, Some(honed.clone()), HEALTH).unwrap();
        let dead = crash_the_sidecar(&state, dir.path());
        let rt = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .build()
            .unwrap();

        let st = state.clone();
        let out = rt
            .block_on(async move {
                tokio::spawn(async move { start_sidecar_async(&st, Some(honed), HEALTH).await })
                    .await
            })
            .unwrap()
            .unwrap();

        assert_eq!(out, StartOutcome::Started);
        revived(&state, dir.path(), &dead);
    }

    #[test]
    fn test_g4_boot_should_replace_a_supervisor_whose_honed_crashed() {
        let _s = serial();
        let dir = tempfile::tempdir().unwrap();
        let state = DaemonState::new(DesktopConfig::default());
        let _c = Cleanup(&state, dir.path().to_path_buf());
        let honed = script(dir.path(), HEALTHY);
        start_sidecar(&state, Some(honed.clone()), HEALTH).unwrap();
        let dead = crash_the_sidecar(&state, dir.path());

        let out =
            boot_sidecar_if_wanted(&state, Some("sidecar"), Some(honed), HEALTH).unwrap();

        assert_eq!(out, Some(StartOutcome::Started));
        revived(&state, dir.path(), &dead);
    }

    #[test]
    fn test_g4_start_should_still_report_already_running_for_a_live_honed() {
        let _s = serial();
        let dir = tempfile::tempdir().unwrap();
        let state = DaemonState::new(DesktopConfig::default());
        let _c = Cleanup(&state, dir.path().to_path_buf());
        let honed = script(dir.path(), HEALTHY);
        start_sidecar(&state, Some(honed.clone()), HEALTH).unwrap();
        let pid = std::fs::read_to_string(dir.path().join("pid")).unwrap();

        let out = start_sidecar(&state, Some(honed), HEALTH).unwrap();

        assert_eq!(out, StartOutcome::AlreadyRunning);
        assert_eq!(starts(dir.path()), 1);
        assert!(alive(pid.trim()));
    }

    // docs/plans/debug-redact-spec.md, type 8: ExternalDaemon's Debug hides the token.
    #[test]
    fn debug_of_an_external_daemon_hides_the_token_and_keeps_the_url() {
        let secret = "tok-test-SECRET-1234";
        let d = ExternalDaemon {
            url: "http://mac.tailnet.ts.net:3117".to_owned(),
            token: Some(secret.to_owned()),
        };
        for out in [format!("{d:?}"), format!("{d:#?}")] {
            assert!(!out.contains(secret), "{out}");
            assert!(out.contains("ExternalDaemon"), "{out}");
            assert!(out.contains("token: Some(<redacted>)"), "{out}");
            assert!(out.contains("http://mac.tailnet.ts.net:3117"), "{out}");
        }
        assert_eq!(
            d.clone().token.as_deref(),
            Some(secret),
            "clone keeps the real value"
        );
    }

    #[test]
    fn debug_of_an_external_daemon_without_a_token_prints_none() {
        let d = ExternalDaemon {
            url: "http://x".to_owned(),
            token: None,
        };
        let out = format!("{d:?}");
        assert!(out.contains("token: None"), "{out}");
        assert!(!out.contains("<redacted>"), "{out}");
    }
}
