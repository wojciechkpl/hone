use std::collections::HashMap;
use std::collections::hash_map::Entry;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

/// Configuration for a single MCP server.
#[derive(Clone, PartialEq, Serialize, Deserialize)]
pub struct McpServerConfig {
    /// Executable to spawn.
    pub command: String,
    /// Arguments passed to the command.
    #[serde(default)]
    pub args: Vec<String>,
    /// Additional env vars. Values may reference `${VAR}` for env interpolation.
    #[serde(default)]
    pub env: HashMap<String, String>,
    /// When `true`, skip this server at startup.
    #[serde(default)]
    pub disabled: bool,
    /// Per-request timeout in milliseconds.
    #[serde(default = "McpServerConfig::default_timeout_ms")]
    pub timeout_ms: u64,
    /// Bound of the startup handshake (`initialize` and the first
    /// `tools/list`) in milliseconds; `0` means no bound. Absent: the larger of
    /// `timeout_ms` and 60 s, so a first `npx` start can download its package.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub handshake_timeout_ms: Option<u64>,
}

impl std::fmt::Debug for McpServerConfig {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let Self {
            command,
            args,
            env,
            disabled,
            timeout_ms,
            handshake_timeout_ms,
        } = self;
        f.debug_struct("McpServerConfig")
            .field("command", command)
            .field("args", args)
            .field("env", &crate::redact::RedactedValues(env))
            .field("disabled", disabled)
            .field("timeout_ms", timeout_ms)
            .field("handshake_timeout_ms", handshake_timeout_ms)
            .finish()
    }
}

impl McpServerConfig {
    fn default_timeout_ms() -> u64 {
        10_000
    }
}

/// Top-level structure of `.hone/mcp.json` and `~/.config/hone/mcp.json`.
///
/// The format is intentionally compatible with Claude Code's `.claude/mcp.json`
/// so users can copy or symlink their existing configs without modification.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct McpConfig {
    #[serde(rename = "mcpServers", default)]
    pub mcp_servers: HashMap<String, McpServerConfig>,
}

/// Result of [`McpConfig::load_for_project`].
#[derive(Debug, Clone, Default)]
pub struct McpLoad {
    pub config: McpConfig,
    /// User-facing warnings (untrusted project file, name clashes).
    pub warnings: Vec<String>,
}

/// True when `project_dir` equals or lies below an entry of `trusted`, after
/// canonicalizing both. Entries that fail to canonicalize are skipped.
pub fn project_is_trusted(project_dir: &Path, trusted: &[PathBuf]) -> bool {
    let Ok(dir) = std::fs::canonicalize(project_dir) else {
        return false;
    };
    trusted
        .iter()
        .filter_map(|t| std::fs::canonicalize(t).ok())
        .any(|t| dir.starts_with(t))
}

/// Read one MCP file; `None` when missing, unreadable or malformed.
fn read_mcp_file(path: &Path) -> Option<McpConfig> {
    match std::fs::read_to_string(path) {
        Ok(text) => match serde_json::from_str::<McpConfig>(&text) {
            Ok(cfg) => Some(cfg),
            Err(e) => {
                tracing::warn!(
                    path = %path.display(),
                    // Not `e`'s message: serde_json quotes the offending value,
                    // which may be a secret.
                    error = %format_args!(
                        "{:?} at line {} column {}",
                        e.classify(),
                        e.line(),
                        e.column()
                    ),
                    "failed to parse MCP config, skipping"
                );
                None
            }
        },
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
        Err(e) => {
            tracing::warn!(
                path = %path.display(),
                error = %e,
                "failed to read MCP config, skipping"
            );
            None
        }
    }
}

impl McpConfig {
    /// Load the user file and, when `project_trusted`, the project file.
    ///
    /// An untrusted project file is not read; one warning says how to trust it.
    /// On a name clash the user entry wins, with a warning per name. Missing or
    /// malformed files are skipped: a bad config must never stop Hone.
    pub fn load_for_project(
        global_path: Option<&Path>,
        project_path: Option<&Path>,
        project_trusted: bool,
    ) -> McpLoad {
        let mut out = McpLoad::default();
        if let Some(cfg) = global_path.and_then(read_mcp_file) {
            out.config.mcp_servers = cfg.mcp_servers;
        }
        let Some(project) = project_path else {
            return out;
        };
        if !project_trusted {
            if project.exists() {
                out.warnings.push(format!(
                    "{} is not loaded: this folder is not trusted; add {} to \
                     [mcp] trusted_projects in the user config.toml to start its MCP servers",
                    project.display(),
                    folder_to_trust(project)
                ));
            }
            return out;
        }
        if let Some(cfg) = read_mcp_file(project) {
            let mut names: Vec<_> = cfg.mcp_servers.into_iter().collect();
            names.sort_by(|a, b| a.0.cmp(&b.0));
            for (name, server) in names {
                match out.config.mcp_servers.entry(name) {
                    Entry::Occupied(e) => out.warnings.push(format!(
                        "MCP server '{}' is in both the user and the project mcp.json; \
                         the user entry is used",
                        e.key()
                    )),
                    Entry::Vacant(e) => {
                        e.insert(server);
                    }
                }
            }
        }
        out
    }

    /// Load and merge global + project files, trusting the project file.
    ///
    /// No trust check: the caller vouches for both files, as `honed` does for the
    /// file named in `HONE_WORKER_MCP_CONFIG`. For a `.hone/mcp.json` found in a
    /// working folder, use [`McpConfig::load_for_project`] with
    /// [`project_is_trusted`]. The user entry wins name clashes. Missing or
    /// malformed files are skipped.
    pub fn load(global_path: Option<&Path>, project_path: Option<&Path>) -> Self {
        Self::load_for_project(global_path, project_path, true).config
    }
}

/// The folder a user would list to trust `project`, quoted for the warning.
///
/// Named only for the usual `<folder>/.hone/mcp.json` layout; otherwise "this folder".
fn folder_to_trust(project: &Path) -> String {
    let folder = std::fs::canonicalize(project).ok().and_then(|file| {
        let hone_dir = file.parent()?;
        if hone_dir.file_name()? != ".hone" {
            return None;
        }
        hone_dir.parent().map(Path::to_path_buf)
    });
    match folder {
        Some(f) => format!("\"{}\"", f.display().to_string().escape_debug()),
        None => "this folder".to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write as _;

    fn write_temp_json(content: &str) -> tempfile::NamedTempFile {
        let mut f = tempfile::NamedTempFile::new().unwrap();
        f.write_all(content.as_bytes()).unwrap();
        f
    }

    #[test]
    fn empty_when_no_files() {
        let cfg = McpConfig::load(None, None);
        assert!(cfg.mcp_servers.is_empty());
    }

    #[test]
    fn parses_minimal_server() {
        let json = r#"{"mcpServers": {"fs": {"command": "npx", "args": ["-y", "server-fs"]}}}"#;
        let f = write_temp_json(json);
        let cfg = McpConfig::load(Some(f.path()), None);

        assert_eq!(cfg.mcp_servers.len(), 1);
        let server = cfg.mcp_servers.get("fs").unwrap();
        assert_eq!(server.command, "npx");
        assert_eq!(server.args, ["-y", "server-fs"]);
        assert!(!server.disabled);
        assert_eq!(server.timeout_ms, 10_000);
    }

    #[test]
    fn global_wins_over_project_on_collision() {
        let global = write_temp_json(
            r#"{"mcpServers": {"shared": {"command": "global-cmd"}, "only-global": {"command": "og"}}}"#,
        );
        let project = write_temp_json(
            r#"{"mcpServers": {"shared": {"command": "project-cmd"}, "only-project": {"command": "op"}}}"#,
        );
        let cfg = McpConfig::load(Some(global.path()), Some(project.path()));

        // The user's entry wins for "shared" (project MCP trust spec, section 3).
        assert_eq!(cfg.mcp_servers["shared"].command, "global-cmd");
        // Both non-colliding servers are present.
        assert!(cfg.mcp_servers.contains_key("only-global"));
        assert!(cfg.mcp_servers.contains_key("only-project"));
        assert_eq!(cfg.mcp_servers.len(), 3);
    }

    #[test]
    fn missing_file_is_silently_skipped() {
        let cfg = McpConfig::load(Some(Path::new("/no/such/file.json")), None);
        assert!(cfg.mcp_servers.is_empty());
    }

    #[test]
    fn malformed_file_is_silently_skipped() {
        let f = write_temp_json("not json at all {{{");
        let cfg = McpConfig::load(Some(f.path()), None);
        assert!(cfg.mcp_servers.is_empty());
    }

    #[test]
    fn disabled_field_defaults_to_false() {
        let json = r#"{"mcpServers": {"s": {"command": "cmd"}}}"#;
        let f = write_temp_json(json);
        let cfg = McpConfig::load(Some(f.path()), None);
        assert!(!cfg.mcp_servers["s"].disabled);
    }

    #[test]
    fn env_vars_are_parsed() {
        let json = r#"{
            "mcpServers": {
                "gh": {
                    "command": "npx",
                    "env": {"GITHUB_TOKEN": "${GITHUB_PERSONAL_ACCESS_TOKEN}"}
                }
            }
        }"#;
        let f = write_temp_json(json);
        let cfg = McpConfig::load(Some(f.path()), None);
        let server = &cfg.mcp_servers["gh"];
        assert_eq!(
            server.env.get("GITHUB_TOKEN").map(String::as_str),
            Some("${GITHUB_PERSONAL_ACCESS_TOKEN}")
        );
    }

    #[test]
    fn explicit_timeout_is_respected() {
        let json = r#"{"mcpServers": {"s": {"command": "cmd", "timeout_ms": 5000}}}"#;
        let f = write_temp_json(json);
        let cfg = McpConfig::load(Some(f.path()), None);
        assert_eq!(cfg.mcp_servers["s"].timeout_ms, 5_000);
    }

    #[test]
    fn claude_code_compatible_format() {
        // This is the exact format from the design doc, lifted from Claude Code's .claude/mcp.json.
        let json = r#"{
            "mcpServers": {
                "filesystem": {
                    "command": "npx",
                    "args": ["-y", "@modelcontextprotocol/server-filesystem", "/workspace"]
                },
                "github": {
                    "command": "npx",
                    "args": ["-y", "@modelcontextprotocol/server-github"],
                    "env": {"GITHUB_PERSONAL_ACCESS_TOKEN": "${GITHUB_TOKEN}"}
                }
            }
        }"#;
        let f = write_temp_json(json);
        let cfg = McpConfig::load(Some(f.path()), None);
        assert_eq!(cfg.mcp_servers.len(), 2);
        assert!(cfg.mcp_servers.contains_key("filesystem"));
        assert!(cfg.mcp_servers.contains_key("github"));
    }
}
