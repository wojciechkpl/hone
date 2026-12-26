//! Hone Desktop core — Tauri 2 shell that spawns or connects to `honed`.
//!
//! Modules:
//! - [`supervisor`] manages a child `honed` process (spawn, health, shutdown,
//!   bounded restart). Unit-tested with a stub child so it does not require
//!   the real binary on `PATH`.
//! - [`commands`] exposes Tauri commands the frontend can invoke.
//! - [`tray`] builds the system-tray menu.
//! - [`config`] reads/writes the GUI's persistent preferences.

pub mod commands;
pub mod config;
mod redact;
pub mod runtime;
pub mod sse;
pub mod supervisor;
pub mod tray;

use std::sync::Arc;

use tauri::Manager;

use crate::commands::DaemonState;
use crate::runtime::RunRegistry;

/// Run the Tauri application. Returns when the user quits.
pub fn run() -> anyhow::Result<()> {
    let cfg = config::DesktopConfig::load_or_default();
    let state = DaemonState::new(cfg);

    // The `mut` is only needed when the `updater` feature is enabled;
    // suppress the unused warning so default builds stay quiet.
    #[cfg_attr(not(feature = "updater"), allow(unused_mut))]
    let mut builder = tauri::Builder::default()
        .plugin(tauri_plugin_notification::init())
        .plugin(tauri_plugin_shell::init())
        .plugin(tauri_plugin_dialog::init());

    // Only register the updater plugin when the `updater` cargo feature
    // is enabled. Adding the plugin without a configured endpoint /
    // signing key is a runtime panic waiting to happen, so we keep it
    // strictly opt-in.
    #[cfg(feature = "updater")]
    {
        builder = builder.plugin(tauri_plugin_updater::Builder::new().build());
    }

    let app = builder
        .manage(state)
        .manage(Arc::new(RunRegistry::new()))
        .invoke_handler(tauri::generate_handler![
            commands::daemon_status,
            commands::daemon_start,
            commands::daemon_boot,
            commands::daemon_stop,
            commands::daemon_set_external,
            commands::run_turn,
            commands::run_cancel,
            commands::run_step,
            commands::run_orchestrate,
            commands::list_agents,
            commands::list_recipes,
            commands::get_agent,
            commands::get_recipe,
            commands::agent_fork,
            commands::list_mcp_marketplace,
            commands::list_mcp_installed,
            commands::mcp_install,
            commands::list_sandbox_policies,
            commands::list_memory,
            commands::memory_stats,
            commands::list_provenance,
            commands::get_provenance_entries,
            commands::verify_provenance,
            commands::list_evals,
            commands::get_eval,
            commands::list_daemons,
            commands::add_daemon,
            commands::remove_daemon,
            commands::switch_daemon,
            commands::reveal_in_finder,
        ])
        .setup(|app| {
            tray::install(app.handle())?;
            Ok(())
        })
        .on_window_event(|window, event| {
            if let tauri::WindowEvent::CloseRequested { api, .. } = event {
                // Hide-on-close so the tray icon stays useful.
                if window.label() == "main" {
                    let _ = window.hide();
                    api.prevent_close();
                }
            }
        })
        .build(tauri::generate_context!())
        .map_err(|e| anyhow::anyhow!("tauri runtime error: {e}"))?;

    app.run(|handle, event| {
        // `Exit` comes only when the app really ends (Cmd+Q, the app menu's
        // Quit, the tray's Quit): closing the window just hides it and never
        // gets here. Stop the managed `honed` so it does not outlive the app.
        if let tauri::RunEvent::Exit = event {
            let sidecar = handle.state::<DaemonState>().sidecar.lock().take();
            if let Some(sup) = sidecar {
                let _ = sup.shutdown();
            }
        }
    });

    Ok(())
}

