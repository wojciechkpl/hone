# Language server trust: spec

Status: implemented, 2026-12-25 (three review rounds). It follows the project MCP trust fix (`docs/plans/project-mcp-trust-spec.md`, PR #148), whose review found this gap.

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
  T -->|no| P{"server command found on PATH?"}
  P -->|yes| W["start nothing; one warning line: not trusted, how to trust<br/>LSP tools answer with an error naming the reason"]
  P -->|no| Q["start nothing; no warning<br/>LSP tools give empty results (as today)"]
```

## Decisions

- **D1. Reuse `[mcp] trusted_projects`.** It is the one trust list there is. It is read from the user `config.toml` only, with `~` expanded, so a project's own `.hone/config.toml` can't trust itself. The key's name is historical. A general trust table can come later, together with `.hone/hooks.toml` (see "Out of scope").
- **D2. When the gate stops a server, the tools stay registered but answer with an error.** Empty results would read as "no errors in this file". The error names the folder and how to trust it, so the model can tell the user.
- **D3. Change only what would have started.** The warning and the error both apply only when the server's command is found on `PATH`.
- **D4. A missing server binary is unchanged, trusted or not.** Without the command on `PATH`, `hone` uses `MockLspBridge`, which gives empty results, as today.
  - Someone without `rust-analyzer` sees nothing new.
  - The model isn't told to trust a folder when trusting it would change nothing.
  - Benchmark containers, which have no language server, behave as before. (Review fix, 2026-12-25.)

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
- `pub fn find_server(language: Language, path_var: Option<&std::ffi::OsStr>, rustup_home: Option<&std::path::Path>) -> Option<std::path::PathBuf>` (review fix, round 2): the server path, only when the server could really start.
  - It is `find_on_path(server_command(language)?, path_var)`, with one exception: rustup's proxy.
  - rustup puts a `rust-analyzer` proxy in `~/.cargo/bin` even when the rust-analyzer component isn't installed. A found `rust-analyzer` is a proxy when either:
    - its canonical path's file name is `rustup` (a symlink);
    - or, on unix, it is the same file (same device and inode) as a `rustup` in the same folder (a hard link).
  - A proxy counts only when some `<rustup_home>/toolchains/*/bin/rust-analyzer` is an executable regular file. With `rustup_home` `None`, a proxy never counts.
  - Nothing is run to decide. Running the proxy would let the repository's `rust-toolchain.toml`, which may name a toolchain by path, choose the binary.
  - Other languages are plain `find_on_path`.
- Re-export all four from `hone_tools::lsp` and from the crate root, next to `MockLspBridge`.

### 2. `hone` start-up (`bins/hone/src/main.rs`)

`detect_lsp_bridge` takes the trusted list (`eff.mcp_trusted_projects`) and decides as follows:
1. **No language detected:** `MockLspBridge`, with no trust check. Nothing is canonicalized, so a trusted entry on an unreachable mount can't stall a start.
2. **Trusted folder:** `hone_config::project_is_trusted(&current_dir, trusted)` is true. Behaviour is as today: start the server, and fall back to the mock if that fails.
3. **Untrusted folder, server found:** `find_server(lang, PATH, rustup_home)` finds it. `rustup_home` is `RUSTUP_HOME` when set and absolute, else `$HOME/.rustup`, else `None`.
   - Start nothing, and use `UnavailableLspBridge` with the reason `language server not started: <folder> is not trusted; add it to [mcp] trusted_projects in the user config.toml`.
   - Print one line to stderr: `hone: warning: not starting <command>: this folder is not trusted; add <folder> to [mcp] trusted_projects in the user config.toml to turn on language-server tools`.
   - `<folder>` is the canonical working folder.
4. **Untrusted folder, server not found:** this includes a rustup proxy with no rust-analyzer component. Start nothing, print nothing, and use `MockLspBridge`, as today.

The TUI and the one-shot paths share this start, so both are covered. The TUI doesn't show stderr; that is the same open follow-up as for the MCP warning.

### 3. Tests

- **`hone-tools`, in process (`find_server`, review fix round 2):**
  - a non-Rust language is the same as `find_on_path`;
  - a plain `rust-analyzer` is found;
  - a symlink to a file named `rustup`, and a hard link to a `rustup` in the same folder, are found only when a toolchain under `rustup_home` has `bin/rust-analyzer`;
  - with `rustup_home` `None`, a proxy is not found.
- **`hone-tools`, in process:**
  - `server_command` for every language;
  - `find_on_path`: order, an executable file versus a non-executable one, a directory with the command's name, empty and relative entries skipped, `None`;
  - `UnavailableLspBridge`: all three methods fail with the reason, and `LspDiagnosticsTool` over it returns an error containing the reason.
- **`hone` binary** (`bins/hone/tests/lsp_trust.rs`):
  - **Setup:** the same harness as `project_mcp_trust.rs`: a temp HOME, a dummy provider, and `--approve no-such-rule hi`, so `hone` exits before any model call. Fake servers named `rust-analyzer`, `gopls` and so on sit in a temp bin folder on `PATH`. Each writes a marker file when started, then exits; the handshake fails and `hone` falls back to the mock.
  - **Untrusted Rust folder, fake on `PATH`:** no marker, and exactly one warning line naming `rust-analyzer`, the folder and `[mcp] trusted_projects`.
  - **Trusted folder:** started for an exact entry, for a folder below a trusted one, and for a `~` entry. No warning.
  - **Untrusted folder, no server on `PATH`:** no marker and no warning.
  - **Untrusted folder, only a rustup proxy** (`rust-analyzer` linked to a fake `rustup`, `RUSTUP_HOME` with no component): no marker, no warning, and the model gets the mock's empty result. With the component present, the warning appears.
  - **No manifest:** no marker and no warning.
  - **A project `.hone/config.toml` listing its own folder:** still untrusted.
  - **Untrusted `package.json`, `go.mod` and `pyproject.toml` folders:** no marker for `typescript-language-server`, `gopls` or `pyright-langserver`.
  - **What the model gets** (review fix, 2026-12-25). A fake model server asks for `lsp_diagnostics`, and the test reads the tool result in the next request:
    - in an untrusted folder with the command on `PATH`, the result is an error containing the reason;
    - in an untrusted folder without it, the result is the mock's empty result, with no error and no mention of trust.
  - Existing tests that need a real language server, if any, trust their folder.

### 4. Docs

- `CHANGELOG.md` gets a Security entry. Users of the LSP tools in their own repos must add those folders to `[mcp] trusted_projects`.
- `docs/configuration.md`: the `trusted_projects` row says it also gates language servers.
- `docs/tutorials/security.md`: the paragraph saying the fix "covers MCP servers only" now covers language servers too. It also says to trust the repository root, not a subfolder. A language server reads above the folder it starts in: Cargo uses the workspace root and every parent `.cargo/config.toml`, and Node looks in parent `node_modules`. (Review fix.)
- `README.md` What's new gets one line.

## Out of scope

- **`honed` worker mode:** it starts language servers only for the languages the operator lists in `HONE_WORKER_LSP_LANGS`. That's an explicit operator choice, so the docs say it runs the repository's code.
- **`.hone/hooks.toml`:** `hone-core` `load_hierarchical` reads it with no trust check, but nothing wires it in yet. Gate it before wiring.
- **The ACP server (`hone acp`):** not wired yet. When it is, it must use the same check for the folder the client picks.
- **Commands named relative to the folder:** a `PATH` holding `.` or an empty entry still lets a trusted folder's `./rust-analyzer` start. That's the user's own `PATH`, and an untrusted folder starts nothing either way.
