# Language server trust: spec

Status: spec written 2026-12-25. It follows the project MCP trust fix (`docs/plans/project-mcp-trust-spec.md`, PR #148), whose review found this gap.

## Problem

At every start, `hone` calls `detect_lsp_bridge()` (`bins/hone/src/main.rs`). That function looks at the working folder and starts a language server with no trust check:

| File in the folder | Server started |
| --- | --- |
| `Cargo.toml` | `rust-analyzer` |
| `pyproject.toml` or `requirements.txt` | `pyright-langserver --stdio` |
| `package.json` | `typescript-language-server --stdio` |
| `go.mod` | `gopls` |

These servers run code from the repository:
- `rust-analyzer` builds build scripts and procedural macros by default, and Cargo reads the repository's `.cargo/config.toml`.
- `typescript-language-server` prefers the TypeScript in the repository's `node_modules`.
- `pyright` runs the Python interpreter a repository config points it at.
- `gopls` runs `go list`, which honours the `toolchain` line in `go.mod`.

So running `hone` in a cloned repository runs that repository's code, whatever `[mcp] trusted_projects` says. Turning the risky options off one server at a time would never be complete, so the fix gates starting the server at all.

## Rule

```mermaid
%%{init: {"themeVariables": {"fontSize": "13px"}, "flowchart": {"nodeSpacing": 25, "rankSpacing": 30, "padding": 8}, "sequence": {"actorMargin": 30, "messageMargin": 25, "boxMargin": 6}, "gantt": {"barHeight": 16, "barGap": 3}}}%%
flowchart TD
  S["hone starts in folder F"] --> L{"a manifest in F<br/>names a language?"}
  L -->|no| M["no server; LSP tools give empty results (as today)"]
  L -->|yes| T{"F, or a folder above F, in [mcp] trusted_projects<br/>of the user config.toml?"}
  T -->|yes| R["start the server (as today)"]
  T -->|no| N["start nothing<br/>LSP tools answer with an error naming the reason"]
  N --> P{"server command found on PATH?"}
  P -->|yes| W["one warning line: not trusted, how to trust"]
  P -->|no| Q["no warning"]
```

## Decisions

- **D1. Reuse `[mcp] trusted_projects`.** It is the one trust list there is. It is read from the user `config.toml` only, with `~` expanded, so a project's own `.hone/config.toml` can't trust itself. The key's name is historical. A general trust table can come later, together with `.hone/hooks.toml` (see "Out of scope").
- **D2. In an untrusted folder, the tools stay registered but answer with an error.** Empty results would read as "no errors in this file". The error names the folder and how to trust it, so the model can tell the user.
- **D3. Warn only when a server would have started.** The warning appears only when the server's command is found on `PATH`. Someone without `rust-analyzer` installed sees nothing new.
- **D4. A missing server binary is unchanged.** As today, `hone` falls back to `MockLspBridge`, which gives empty results.

## Contract

### 1. `hone-tools` (`crates/hone-tools/src/lsp/`)

- `pub fn server_command(language: Language) -> Option<&'static str>`:
  - `Rust` gives `"rust-analyzer"`, `Python` gives `"pyright-langserver"`, `TypeScript` and `JavaScript` give `"typescript-language-server"`, `Go` gives `"gopls"`;
  - every other language gives `None`;
  - `StdioLspBridge::for_language` uses it, so the names live in one place.
- `pub fn find_on_path(command: &str, path_var: Option<&std::ffi::OsStr>) -> Option<std::path::PathBuf>`:
  - returns the first `PATH` entry, in order, holding a regular file named `command` with an execute bit;
  - skips empty and relative entries, so a repository can't make `./rust-analyzer` count;
  - skips directories and files that aren't executable;
  - `None` for `path_var` gives `None`.
- `pub struct UnavailableLspBridge` with `pub fn new(reason: impl Into<String>) -> Self`, implementing `LspBridge`:
  - `diagnostics`, `hover` and `code_actions` each return `Err(ToolError::Other(..))`, with a message that contains `reason`;
  - it starts no process.
- Re-export all three from `hone_tools::lsp` and from the crate root, next to `MockLspBridge`.

### 2. `hone` start-up (`bins/hone/src/main.rs`)

`detect_lsp_bridge` takes the trusted list (`eff.mcp_trusted_projects`) and decides as follows:
1. **No language detected:** `MockLspBridge`, with no trust check. Nothing is canonicalized, so a trusted entry on an unreachable mount can't stall a start.
2. **Trusted folder:** `hone_config::project_is_trusted(&current_dir, trusted)` is true. Behaviour is as today: start the server, and fall back to the mock if that fails.
3. **Untrusted folder:**
   - start nothing, and use `UnavailableLspBridge` with the reason `language server not started: <folder> is not trusted; add it to [mcp] trusted_projects in the user config.toml`;
   - when `find_on_path(server_command(lang), PATH)` finds the command, print one line to stderr: `hone: warning: not starting <command>: this folder is not trusted; add <folder> to [mcp] trusted_projects in the user config.toml to turn on language-server tools`;
   - `<folder>` is the canonical working folder.

The TUI and the one-shot paths share this start, so both are covered. The TUI doesn't show stderr; that is the same open follow-up as for the MCP warning.

### 3. Tests

- **`hone-tools`, in process:**
  - `server_command` for every language;
  - `find_on_path`: order, an executable file versus a non-executable one, a directory with the command's name, empty and relative entries skipped, `None`;
  - `UnavailableLspBridge`: all three methods fail with the reason, and `LspDiagnosticsTool` over it returns an error containing the reason.
- **`hone` binary** (`bins/hone/tests/lsp_trust.rs`):
  - **Setup:** the same harness as `project_mcp_trust.rs`: a temp HOME, a dummy provider, and `--approve no-such-rule hi`, so `hone` exits before any model call. Fake servers named `rust-analyzer`, `gopls` and so on sit in a temp bin folder on `PATH`. Each writes a marker file when started, then exits; the handshake fails and `hone` falls back to the mock.
  - **Untrusted Rust folder, fake on `PATH`:** no marker, and exactly one warning line naming `rust-analyzer`, the folder and `[mcp] trusted_projects`.
  - **Trusted folder:** started for an exact entry, for a folder below a trusted one, and for a `~` entry. No warning.
  - **Untrusted folder, no server on `PATH`:** no marker and no warning.
  - **No manifest:** no marker and no warning.
  - **A project `.hone/config.toml` listing its own folder:** still untrusted.
  - **Untrusted `package.json`, `go.mod` and `pyproject.toml` folders:** no marker for `typescript-language-server`, `gopls` or `pyright-langserver`.
  - Existing tests that need a real language server, if any, trust their folder.

### 4. Docs

- `CHANGELOG.md` gets a Security entry. Users of the LSP tools in their own repos must add those folders to `[mcp] trusted_projects`.
- `docs/configuration.md`: the `trusted_projects` row says it also gates language servers.
- `docs/tutorials/security.md`: the paragraph saying the fix "covers MCP servers only" now covers language servers too.
- `README.md` What's new gets one line.

## Out of scope

- **`honed` worker mode:** it starts language servers only for the languages the operator lists in `HONE_WORKER_LSP_LANGS`. That's an explicit operator choice, so the docs say it runs the repository's code.
- **`.hone/hooks.toml`:** `hone-core` `load_hierarchical` reads it with no trust check, but nothing wires it in yet. Gate it before wiring.
- **The ACP server (`hone acp`):** not wired yet. When it is, it must use the same check for the folder the client picks.
- **Commands named relative to the folder:** a `PATH` holding `.` or an empty entry still lets a trusted folder's `./rust-analyzer` start. That's the user's own `PATH`, and an untrusted folder starts nothing either way.
