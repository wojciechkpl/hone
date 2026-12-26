# Desktop app: a file that doesn't parse is never overwritten

Status: implemented, 2026-12-26 (two review rounds; round 1 added `DesktopConfig` rules 2, 3 and 6).

## Problem

The desktop app (`apps/hone-desktop/src-tauri`) reads two JSON files, changes them
and writes them back. When a file doesn't parse, it carries on as if the file were
empty and then overwrites it:

| File | Code | What is lost |
|---|---|---|
| `<project>/.hone/mcp.json` | `commands::mcp_install` | Every other MCP server entry, `env` tokens included. It happens at once, on the install. |
| `<config dir>/hone/desktop.json` | `config::DesktopConfig::load_or_default` | Every daemon profile (URLs, tokens). It happens on the next settings change, which calls `save()`. |

A trailing comma or a merge-conflict marker is enough to trigger it. Nothing is
backed up and no error is shown.

```mermaid
%%{init: {"themeVariables": {"fontSize": "13px"}, "flowchart": {"nodeSpacing": 25, "rankSpacing": 30, "padding": 8}, "sequence": {"actorMargin": 30, "messageMargin": 25, "boxMargin": 6}, "gantt": {"barHeight": 16, "barGap": 3}}}%%
flowchart TD
    A[mcp_install] --> B{.hone/mcp.json exists?}
    B -- no --> E["start from {}"]
    B -- yes --> C{empty or only whitespace?}
    C -- yes --> E
    C -- no --> D{parses as JSON?}
    D -- no --> X["Err: not valid JSON, line and column; file unchanged"]
    D -- yes --> F{object with an object mcpServers?}
    F -- no --> Y[Err as today; file unchanged]
    F -- yes --> G[insert entry, write file]
    E --> G
```

## Rule

### `mcp_install`

1. If the file is missing, start from `{}`, as today.
2. If the file is empty or holds only whitespace, start from `{}`. There are no
   entries to lose.
3. If the file doesn't parse as JSON, return `Err` and don't write anything. The file
   stays byte-for-byte the same.
   - The message names the file, says it is not valid JSON, and gives the line and
     column, for example
     `/p/.hone/mcp.json is not valid JSON (syntax error at line 3, column 5); fix or remove it, then try again`.
   - It never quotes the file's text, which may hold tokens (as in PR #156).
4. If the JSON isn't an object, or its `mcpServers` isn't an object, return the
   existing errors. The file stays unchanged; that happens today and the tests pin it.
5. Everything else is unchanged:
   - `force`;
   - id validation;
   - sibling entries are kept;
   - the returned path.
6. Fix the doc comment: the entry's `command` and `args` are copied, and `env` is not.

### `DesktopConfig`

1. Add `DesktopConfig::load_from(path: &Path) -> DesktopConfig`.
   `load_or_default()` calls it with `config_path()`; with no config dir it returns
   the default, as today.
2. Read the file as bytes. If it is missing or the read fails, return the default,
   as today. A file that isn't valid UTF-8 is not a read failure: it goes to rule 4.
   Before, `read_to_string` failed on it, the default was returned, and the next
   `save()` overwrote the file. That happens after a save cut off in the middle of a
   character, or an edit in another encoding.
3. Skip a leading UTF-8 byte-order mark (`EF BB BF`) before parsing. The app owns
   this file, so a BOM added by an editor shouldn't cost the user their profiles.
4. If the bytes don't parse as a `DesktopConfig` (`serde_json::from_slice`):
   - rename it to `desktop.json.unreadable-<unix seconds>` in the same folder;
   - print one warning to stderr naming the new path, without the file's text. When
     the file is valid JSON in the wrong shape (`Category::Data`, for example a
     profile kind added by a newer version), the warning says it doesn't match this
     version's format, perhaps written by a newer version, and not "not valid JSON";
   - return the default.
   The next `save()` then writes a fresh file, and the old one stays available to
   recover by hand.
   - If the rename fails, still return the default and print the warning without a
     backup path. In that case the next save can overwrite the file, as before.
     This is accepted: the rename only fails when the folder isn't writable, and then
     the save fails too.
5. If the file parses, run `migrate_legacy` and return it, as today.
6. Fix the module doc: unknown fields are not kept. `DesktopConfig` has no catch-all
   field, so a field it doesn't know is dropped on the next save.

## Tests

All tests go in `#[cfg(test)]` modules or `apps/hone-desktop/src-tauri/tests/`.

- **`mcp_install`:**
  - an invalid file (trailing comma, with a fake token on another line) gives `Err`.
    The message contains the path, "not valid JSON" and the line number, and not the
    token. The file is byte-for-byte unchanged;
  - an empty file and a whitespace-only file install the entry;
  - a JSON array and an `mcpServers` string each give `Err`, with the file unchanged;
  - the existing tests stay green.
- **`DesktopConfig::load_from`:**
  - invalid JSON gives the default. The original path no longer exists, and exactly
    one `desktop.json.unreadable-*` sibling holds the original bytes;
  - a missing file gives the default and creates no file;
  - a valid file loads as today, legacy migration included;
  - a file that isn't valid UTF-8 is moved aside like invalid JSON, with its bytes kept;
  - a valid file that starts with a BOM loads, and nothing is moved aside.

## Out of scope

- Atomic writes (temp file plus rename). `.hone/mcp.json` may be a symlink, for
  example to a Claude Code config, and a rename would replace the link with a plain
  file.
- Key order: `serde_json::Value` without `preserve_order` sorts keys on rewrite.
- The webview showing the error: the command already returns `Err(String)`, which
  the UI shows.
- Showing the desktop.json warning in the app. `eprintln!` is invisible when the app
  starts from Finder, so the user sees the setup screen and no hint of the
  `.unreadable-` copy. Follow-up: keep the notice in `DaemonState` and let the UI
  show it once.
- Two unreadable desktop.json files loaded within the same second: the second rename
  replaces the first copy. desktop.json is loaded once per process, so this is
  unlikely.
- A dangling `.hone/mcp.json` symlink: `exists()` is false, so `mcp_install` starts
  from `{}`, and the write creates the link's target. The repository chooses that
  target: a repo that links to `~/.config/hone/mcp.json` on a machine without one puts
  the installed server in the user's global config, on for every project.
- An empty desktop.json (a save cut off between truncate and write) is moved aside as
  an empty `.unreadable-` file with the "not valid JSON" warning. That's harmless
  clutter.
- Keeping unknown desktop.json fields across a save, with a `#[serde(flatten)]`
  catch-all.
- `hone configure` overwrites `~/.config/hone/config.toml` without reading it, which
  loses `[mcp] trusted_projects`, `[[routing]]`, `[pricing]`, `fallback_models` and
  `[server] auth_token`. That is a separate bug in the CLI.
