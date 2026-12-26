# `hone configure`: change only `[provider]`, never the rest of the file

Status: implemented, 2026-12-25 (two review rounds, both APPROVE); review round 1 added rules 4 (read-only file, symlink errors), 8 (comments above a removed key), 12 (other users' access), 13 (the note's model id) and 13a (still refused); round 2 made rule 12 clear the group bits too and added the read-only folder check to rule 4.

## Problem

`hone configure` (`bins/hone/src/configure.rs`, `run_wizard`) asks for a provider, a
key and a model, then writes `~/.config/hone/config.toml` with `std::fs::write`. It
never reads the file first, so every run replaces the whole file with a three- or
four-line `[provider]` table. Everything else in the file is lost, with no backup and
no warning:

| Lost | Why it matters |
|---|---|
| `[mcp] trusted_projects` | It decides which projects may start their MCP servers and, since PR #155, their language servers. After a re-run, every project is untrusted again. |
| `[[routing]]`, `fallback_models` | Tier routing and fallbacks stop working. |
| `[pricing."provider:model"]` | Cost figures fall back to built-in prices. |
| `[server] auth_token` | The token that clients use to reach `honed`. |
| `default_model`, `[providers.*]`, `[budget]`, `[sandbox]`, `[context]`, `[memory]`, `[retrieval]`, comments | Everything else the user wrote. |

`configure` runs before `hone` loads any config (`main.rs`, `HoneCmd::Configure`), so
a file that doesn't parse is overwritten the same way. A crash or a full disk in the
middle of `std::fs::write` leaves a cut-off file.

```mermaid
%%{init: {"themeVariables": {"fontSize": "13px"}, "flowchart": {"nodeSpacing": 25, "rankSpacing": 30, "padding": 8}, "sequence": {"actorMargin": 30, "messageMargin": 25, "boxMargin": 6}, "gantt": {"barHeight": 16, "barGap": 3}}}%%
flowchart TD
    A[hone configure] --> B[check_existing]
    B -- "Err: not UTF-8, not TOML, provider not a table, unreadable" --> X["print the error and stop; no prompts, file unchanged"]
    B -- Ok --> C[prompts: provider, key, model]
    C --> D[save_provider]
    D --> E{file exists?}
    E -- no --> F["new document"]
    E -- yes --> G{reads and parses?}
    G -- no --> X2["Err; file unchanged"]
    G -- yes --> H[set or remove the four provider keys only]
    F --> H
    H --> I["write a temp file next to the real file, then rename it over"]
    I --> J{top-level default_model set?}
    J -- yes --> K["note: default_model wins over the model you chose"]
    J -- no --> L[done]
    K --> L
```

## Rule

### Reading

1. If `config.toml` doesn't exist, or holds only whitespace, start from an empty
   document.
2. Otherwise read it as bytes, then:
   - if it isn't valid UTF-8, refuse;
   - if it doesn't parse as TOML, refuse;
   - if it parses but `provider` is not a table (for example `provider = "x"` or
     `[[provider]]`), refuse.
   A `[provider]` table, an inline table (`provider = { ... }`) and dotted keys
   (`provider.name = ...`) are all tables.
3. Refusing means: return `Err`, write nothing, and leave the file byte-for-byte the
   same. The message names the file, says what is wrong and ends with
   `fix or remove it, then run \`hone configure\` again`. For a TOML error it gives
   the line and column, for example
   `/home/u/.config/hone/config.toml is not valid TOML (line 3, column 7); fix or remove it, then run \`hone configure\` again`.
   It never quotes the file's text: the file holds API keys and tokens (as in
   PR #156). `toml_edit`'s own `Display` quotes the line, so build the message from
   the error's span.
4. Any other read error (a directory at the path, no permission) is an `Err` that
   names the file. A symlink whose target doesn't exist is refused
   (`... is a symlink to a missing file`), so the wizard never creates a file in a
   place the user didn't pick. Any other failure to follow the link (a loop, no
   permission) is an `Err` that names the link and shows the I/O error; it doesn't
   say "missing".
   A file this user can't write (mode `0444`, another owner, an ACL) is refused. The
   check opens the file for writing, without creating, truncating or writing:
   `... is read-only; make it writable or remove it, then run \`hone configure\` again`.
   The rename in rule 11 would otherwise replace it, since a rename needs write
   permission on the folder, not the file. A read-only filesystem gets the same
   message. If the folder that holds the file (the target's folder, for a symlink)
   exists and its mode has no owner-write bit, `check_existing` refuses too
   (`<folder> is read-only; ...`), so the user finds out before the prompts and not
   at the rename. Only `check_existing` checks the folder; `save_provider` leaves it
   to the rename, which fails cleanly (rule 11, case 20).

### When the wizard checks

5. `run_wizard` calls `check_existing(&path)` before the first prompt. If it fails,
   the wizard prints the error and stops, so the user doesn't type a key for nothing.
6. `save_provider` reads and checks the file again when it writes: the file may have
   changed while the user answered the prompts.

### Changing the document

7. Use `toml_edit` (add it to the workspace dependencies), so that everything outside
   the keys below keeps its content, comments and order. `toml_edit` may change line
   endings and spacing (see Out of scope); it never drops a key or a comment.
8. In the `provider` table, and nowhere else:
   - set `name` and `model`;
   - set `api_key` when the chosen provider takes a key, and remove it otherwise, so
     an old provider's key isn't left behind under a provider that doesn't use it;
   - set `base_url` when the chosen provider has one, and remove it otherwise (for
     example after switching from Ollama to Anthropic).
   Other keys and comments inside the table stay. When a key is removed, the comment
   lines above it stay: they move to the next plain key that follows it in the table
   (not a dotted key or a subtable, where `toml_edit` doesn't print them), or, if
   there is none, to the end of the table. A comment at the end of the removed
   key's own line goes with it. If there is no `provider` table, add one; where it
   goes in the file doesn't matter.
9. Keep `build_toml(provider, api_key, model) -> String`: the text for a new file,
   the same as rule 8 applied to an empty document. Its output must still load with
   `ConfigLayer::from_toml` and resolve without warnings, as the current tests check.

### Writing

10. If the path is a symlink, write to its final target, so the link stays a link
    (a dotfiles repo, for example).
11. Write the new text to a temporary file in the target's directory, created with
    `create_new`, flush and sync it, then rename it over the target. If any step
    fails, remove the temporary file (only if this run created it) and return the
    `Err`; the target is unchanged. No temporary file is left behind on success or
    failure.
12. Permissions: an existing file keeps its mode. A new file is created with mode
    `0600` on Unix, because it holds an API key. Parent directories are created as
    today. One exception on Unix: when the saved document holds a secret
    (`[provider] api_key` or `[server] auth_token`) and the mode gives the group or
    other users any access, clear those bits (`mode & !0o077`), set
    `SaveReport.mode_tightened`, and have `run_wizard` print
    `Note: <path> holds a key, so only you can read it now (mode 0600).`
    with the real mode. Files written by the old wizard were `0644`. The group bits
    go too: on macOS every account's primary group is `staff`, so `0640` would still
    let every local user read the key.

### Telling the user

13. `save_provider` returns a `SaveReport` (fields in the contract below). Its
    `default_model` is `Some(value)` when the saved file has a top-level
    `default_model`, which takes precedence over `[provider] model` (see `resolve.rs`,
    model choice). `default_model_note` then returns
    `Note: default_model = "<value>" in <path> takes precedence over the model you chose; remove that line to use <id>.`
    and `run_wizard` prints it. `<id>` is `model_id(provider, model)`, built with the
    resolver's prefix map: `anthropic` → `anthropic:`, `openai`, `deepseek` and
    `openrouter` → `openai:`, `ollama` → `ollama:`, `claude-cli` → `claude-cli:`.
    There is no note when `default_model` equals that id. The wizard doesn't edit
    `default_model` itself.
13a. After writing, `save_provider` loads the saved text the way `hone` does
    (`ConfigLayer::from_toml`, then `resolve` with only the user layer and no
    environment). If that fails, `SaveReport.still_refused` holds the reason and
    `run_wizard` prints `Note: hone will still refuse <path>: <reason>`, so a bad
    value the wizard didn't change (outside `[provider]`, or an unknown key inside
    it) is reported now and not on the next run. The reason is the same text `hone`
    prints when it refuses the file at startup (C12): key names and the offending
    ids or numbers. Parser messages are cut at the first quote, so they never carry a
    string value such as a key.
14. The success line says the file was updated and the other settings were kept,
    for example `Saved [provider] in <path>; other settings in the file are unchanged.`
    For a new file, `Created <path>.`
15. Update the module doc (lines 1–6): the wizard updates `[provider]` in
    `config.toml` and keeps everything else.

## Contract for the tests

In-module tests in `bins/hone/src/configure.rs` (the crate is a binary), using
`tempfile` (already a dev-dependency):

```rust
pub(crate) struct SaveReport {
    pub default_model: Option<String>,
    pub mode_tightened: bool,
    pub still_refused: Option<String>,
}

fn model_id(provider: &ProviderEntry, model: &str) -> String;

fn default_model_note(
    path: &Path,
    default_model: Option<&str>,
    provider: &ProviderEntry,
    model: &str,
) -> Option<String>;

/// Ok when the file is missing or would be accepted by `save_provider`.
fn check_existing(path: &Path) -> anyhow::Result<()>;

fn save_provider(
    path: &Path,
    provider: &ProviderEntry,
    api_key: Option<&str>,
    model: &str,
) -> anyhow::Result<SaveReport>;
```

Cases:

1. New file: parent directories and the file are created; the file loads and
   resolves to the wizard's model; the mode is `0600` on Unix; `default_model` is
   `None`.
2. Existing file with comments, top-level keys other than `default_model`, `[mcp]
   trusted_projects`, `[[routing]]`, `[pricing."anthropic:..."]`, `fallback_models`,
   `[server] auth_token`, `[budget]` and `[providers.ollama]`: after the save, every
   line outside `[provider]` is still there, in the same order; parsed with
   `toml::Value`, the document without `provider` is equal to the original without
   `provider`; the file loads, and `trusted_projects` resolves as before.
3. Switching providers: Ollama with `base_url` to Anthropic gives `api_key` and no
   `base_url`; Anthropic with `api_key` to Ollama gives no `api_key` and the Ollama
   `base_url`.
4. A comment and an extra key inside `[provider]` are kept.
5. Inline-table and dotted-key `provider` forms are updated in place and the file
   loads.
6. An empty or whitespace-only file is treated as a new file.
7. Invalid TOML: `save_provider` and `check_existing` return `Err`; the message holds
   the path, the line and the column, and none of the file's text (put a
   secret-looking value next to the error); the file's bytes are unchanged.
8. Not UTF-8: `Err`; the bytes are unchanged.
9. `provider = "x"` and `[[provider]]`: `Err`; the bytes are unchanged.
10. A directory at the path: `Err`.
11. Unix: a symlink to a file elsewhere stays a symlink after the save; the target
    holds the update and keeps its other settings. A symlink to a missing file is
    refused and no target is created.
12. Unix: an existing file with mode `0640` still has `0640` after the save.
13. `default_model = "ollama:qwen2.5-coder"` in the file: the save keeps it and
    returns it in `SaveReport.default_model`.
14. No temporary file is left in the directory after a save or a refused save.

Added in review round 1 (22 and 23 in round 2):

15. `model_id`: `deepseek` and `openrouter` give `openai:<model>`; the others give
    their own prefix. `default_model_note` is `None` with no `default_model` and when
    it equals `model_id(...)`; otherwise it names the path, the value and the id.
16. Switching Anthropic to Ollama on a `[provider]` with a comment line above
    `api_key`, and switching Ollama to Anthropic with a comment line above
    `base_url` as the last key: the comment lines are still in the file and the
    file loads.
17. Unix: an existing `0644` file saved with an API key becomes `0600` and
    `mode_tightened` is true; a `0644` file with `[server] auth_token` saved for
    Ollama also becomes `0600`; a `0640` file with a key becomes `0600`; a `0644`
    file with neither stays `0644` and `mode_tightened` is false; a `0600` file with
    a key stays `0600` with `mode_tightened` false. Case 12 uses a file without a
    secret, so its `0640` stays.
18. Unix: a `0444` file is refused by `check_existing` and `save_provider`, the
    message says read-only, and the bytes and mode are unchanged.
19. Unix: a symlink loop is refused; the message names the link and doesn't say
    "missing".
20. Unix: a write that fails (the folder made read-only after the file was written)
    returns `Err`, leaves no temporary file and leaves the target unchanged.
21. `still_refused`: `None` for a file that loads; `Some` for a file with a bad
    value outside `[provider]` (for example `[budget] daily_limit_usd = -1.0`) and
    for an unknown key inside `[provider]`, and the reason names the table or key.
    The save itself succeeds in both cases.
22. Unix: a writable file in a folder with mode `0555` is refused by
    `check_existing`; the message names the folder and says read-only; the file is
    unchanged. (Skip when running as root: probe by creating a file in the folder.)
23. Comment above a removed key whose next item in `[provider]` is a dotted key
    (`sub.x = 1`): the comment is still in the file.

## Out of scope

- The project file `.hone/config.toml`. It may also set `default_model`; the note
  in rule 13 only looks at the user file.
- `[providers.*]` tables and environment variables, which can also supply keys and
  endpoints. The wizard doesn't read or change them.
- Checking the rest of the file against the schema (unknown keys, the loader's
  64 KiB limit). The wizard changes only `[provider]`; `hone` reports the rest when
  it loads the file, as today.
- Formatting `toml_edit` changes without losing anything: a CRLF file comes back
  with LF line endings; top-level dotted `provider.*` keys mixed with other
  top-level keys are grouped together; keys added to an inline table get
  `toml_edit`'s spacing; a new `[provider]` may land before a comment at the end of
  the file; a BOM is dropped.
- Comment lines above a removed key are moved only in a `[provider]` table. In an
  inline table or with dotted `provider.*` keys they go with the key. When the
  removed key was the last one and the wizard has just added `api_key`, the moved
  comment ends up above `api_key`.
- Side effects of writing through a rename: other hard links to the file keep the
  old text; the owner, group and extended attributes aren't copied; a folder
  without write permission makes the save fail even when the file itself is
  writable.
- Grammar: `toml_edit` 0.25 reads TOML 1.1 and the loader (`toml` 0.8) reads 1.0. A
  file that uses 1.1-only syntax passes the wizard's check and still fails to load,
  as it did before; the wizard doesn't make it worse.
- A backup copy. The rest of the file is no longer touched, and a copy would put the
  API key in a second file.
- The key prompt echoing the key, and the stale model catalogue
  (`claude-sonnet-4-5` and so on).
