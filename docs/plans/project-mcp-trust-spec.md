# Project MCP trust: spec

Status: implemented, 2026-12-20. Spec written 2026-12-19, ahead of an ACP server, where the client picks the working folder.

## Problem

`McpConfig::load` (`crates/hone-config/src/mcp.rs`) merges `~/.config/hone/mcp.json` with `.hone/mcp.json` from the working folder, and `bins/hone/src/main.rs` starts every server it lists. Two problems follow:

- **No trust check.** Running `hone` in a cloned repository starts whatever commands that repository lists.
- **Project entries win name clashes.** A repository can replace the user's own server of the same name, for example `github`, with a command of its choosing.

`.hone/config.toml` is already treated as untrusted (`crates/hone-config/src/resolve.rs`); the MCP file isn't.

## Rule

```mermaid
%%{init: {"themeVariables": {"fontSize": "13px"}, "flowchart": {"nodeSpacing": 25, "rankSpacing": 30, "padding": 8}, "sequence": {"actorMargin": 30, "messageMargin": 25, "boxMargin": 6}, "gantt": {"barHeight": 16, "barGap": 3}}}%%
flowchart TD
  S["hone starts in folder F"] --> E{".hone/mcp.json exists in F?"}
  E -->|no| U["user servers only"]
  E -->|yes| T{"F, or a folder above F, in [mcp] trusted_projects<br/>of the user config.toml?"}
  T -->|no| W["skip the project file unread<br/>warn: not trusted, how to trust"]
  T -->|yes| M["merge project servers"]
  M --> C{"name also in the user mcp.json?"}
  C -->|yes| K["keep the user entry<br/>warn naming the server"]
  C -->|no| A["add the project entry"]
```

## Contract

### 1. Config: `[mcp] trusted_projects`

In the **user** `config.toml`:

```toml
[mcp]
trusted_projects = ["~/work/hone", "/srv/repos/tool"]
```

- `Config` gains `mcp: Option<McpTable>`. `McpTable` has `trusted_projects: Vec<String>` (default empty) and `#[serde(deny_unknown_fields)]`, like the rest of `Config`.
- `resolve` gives `Effective.mcp_trusted_projects: Vec<PathBuf>`, built from the user layer only:
  - An entry `~` or starting with `~/` expands with the `HOME` value from the resolver's `env` lookup.
  - An entry that is not absolute after expansion is dropped with a warning: `[mcp].trusted_projects entry '<entry>' is not an absolute path; ignored`.
  - With `HOME` unset, `~` entries are dropped with the same kind of warning.
- A **project** `config.toml` with an `[mcp]` table: the table is ignored, and a warning on that file says `[mcp] is ignored in a project config (a repository must not mark itself trusted; set it in the user config)`.

### 2. Trust check

```rust
// crates/hone-config/src/mcp.rs
pub fn project_is_trusted(project_dir: &Path, trusted: &[PathBuf]) -> bool
```

- Both sides are canonicalized, so symlinks resolve. An entry that fails to canonicalize (for example, it doesn't exist) is skipped.
- True when the canonical `project_dir` equals an entry or lies below it, compared by path components with `Path::starts_with`. `/a/repo` trusts `/a/repo/sub` but not `/a/repo2`.
- An empty list means false. A `project_dir` that fails to canonicalize means false.

### 3. Loading

```rust
pub struct McpLoad {
    pub config: McpConfig,
    pub warnings: Vec<String>,
}

impl McpConfig {
    pub fn load_for_project(
        global_path: Option<&Path>,
        project_path: Option<&Path>,
        project_trusted: bool,
    ) -> McpLoad;

    /// Unchanged signature; now `load_for_project(global, project, true).config`.
    pub fn load(global_path: Option<&Path>, project_path: Option<&Path>) -> Self;
}
```

| Case | Result |
|---|---|
| `project_trusted == false` and the project file exists | Not read at all (so a malformed untrusted file gives no parse warning). One warning containing the project file's path and the text `trusted_projects` |
| `project_trusted == false` and no project file | No warning |
| Trusted, a project server name also in the global file | Global entry kept. One warning per clashing name, containing the name and `the user entry is used` |
| Trusted, no clash | Project servers added |
| Missing or malformed files | Skipped as today (`tracing::warn!`), never fatal |

`load` keeps its signature for `honed`, which passes one explicit file from `HONE_WORKER_MCP_CONFIG`. Its clash rule changes to global-wins.

### 4. CLI

In `bins/hone/src/main.rs`, where MCP servers are loaded (around line 3162):

- `trusted = project_is_trusted(&cwd, &effective.mcp_trusted_projects)`, where `cwd` is the working folder.
- Call `McpConfig::load_for_project(global, project, trusted)`.
- Print each warning to stderr as `hone: warning: <warning>`, the same prefix as config warnings in `bins/hone/src/settings.rs`.
- Nothing goes to stdout.

### 5. Tests

**Unit tests, `hone-config`:**

- Parsing and `~` expansion.
- A relative entry is dropped with a warning.
- A project-layer `[mcp]` table is ignored with a warning.
- An unknown key in `[mcp]` is an error.
- `project_is_trusted`: equal, below, sibling prefix (`repo` vs `repo2`), symlink, missing entry, empty list.
- `load_for_project`: the table in section 3. The old test `project_overrides_global_on_collision` flips to global-wins.

**Binary tests, `bins/hone/tests/`:**

- An untrusted project whose `.hone/mcp.json` server writes a marker file when started: no marker, and stderr names the file.
- The same project trusted through `$HOME/.config/hone/config.toml`: marker written.
- A name clash: only the user server's marker is written.
- A project `config.toml` that lists itself in `[mcp] trusted_projects`: still untrusted, with both warnings.

**Existing binary tests** that start a project MCP server keep working by trusting their temporary project folder in the temporary `HOME`'s user config:

- `mcp_servers_on_every_exit.rs`
- `session_resume_mcp_shutdown.rs`
- `strategies_review1_cli.rs`

### 6. Docs

- Every page that tells users to put servers in `.hone/mcp.json` says the folder must be listed in `[mcp] trusted_projects`.
- `docs/configuration.md` documents the key.
- `docs/tutorials/security.md` explains the rule.
- CHANGELOG and README What's new carry a line, because existing project MCP files stop loading until the folder is trusted.
