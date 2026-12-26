//! Interactive configuration wizard for `hone configure`.
//!
//! Guides the user through provider selection, API key entry, and model
//! selection, then updates the `[provider]` table of `~/.config/hone/config.toml` and keeps
//! everything else in the file (other tables, comments, order). A file that doesn't parse is
//! refused, never overwritten (`docs/plans/configure-keeps-config-spec.md`).
//!
//! Input is read via `std::io::stdin().read_line()`.

use std::io::{self, BufRead, Write};
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};

// ── Provider catalogue ────────────────────────────────────────────────────────

struct ProviderEntry {
    name: &'static str,
    display: &'static str,
    models: &'static [&'static str],
    /// Hint shown next to the API key prompt.
    key_hint: &'static str,
    /// Optional fixed base URL (used for OpenRouter / DeepSeek).
    base_url: Option<&'static str>,
    /// Whether this provider requires an API key.
    needs_key: bool,
}

const PROVIDERS: &[ProviderEntry] = &[
    ProviderEntry {
        name: "anthropic",
        display: "Anthropic (Claude)",
        models: &[
            "claude-sonnet-4-5",
            "claude-opus-4-5",
            "claude-haiku-4-5",
            "claude-3-7-sonnet-latest",
        ],
        key_hint: "sk-ant-...",
        base_url: None,
        needs_key: true,
    },
    ProviderEntry {
        name: "openai",
        display: "OpenAI",
        models: &["gpt-4o", "gpt-4o-mini", "gpt-4-turbo", "o3-mini"],
        key_hint: "sk-...",
        base_url: None,
        needs_key: true,
    },
    ProviderEntry {
        name: "deepseek",
        display: "DeepSeek",
        models: &["deepseek-chat", "deepseek-coder", "deepseek-reasoner"],
        key_hint: "sk-...",
        base_url: Some("https://api.deepseek.com"),
        needs_key: true,
    },
    ProviderEntry {
        name: "openrouter",
        display: "OpenRouter",
        models: &[
            "anthropic/claude-sonnet-4-5",
            "openai/gpt-4o",
            "google/gemini-2.5-pro",
            "meta-llama/llama-3.3-70b-instruct",
        ],
        key_hint: "sk-or-...",
        base_url: Some("https://openrouter.ai/api/v1"),
        needs_key: true,
    },
    ProviderEntry {
        name: "ollama",
        display: "Ollama (local)",
        models: &["llama3.2", "llama3.1", "qwen2.5-coder", "mistral"],
        key_hint: "(no key needed)",
        base_url: Some("http://localhost:11434"),
        needs_key: false,
    },
    ProviderEntry {
        name: "claude-cli",
        display: "Claude CLI (claude binary)",
        models: &["claude-sonnet-4-5", "claude-opus-4-5"],
        key_hint: "(no key needed — uses your Claude CLI login)",
        base_url: None,
        needs_key: false,
    },
];

// ── Wizard entry point ────────────────────────────────────────────────────────

/// Run the interactive configure wizard. On success it updates `[provider]` in
/// `~/.config/hone/config.toml` (creating the file if needed) and keeps the rest.
pub fn run_wizard() -> Result<()> {
    // Refuse a file we can't update before asking the user anything.
    let config_path = config_path()?;
    check_existing(&config_path)?;

    let stdin = io::stdin();
    let mut input = stdin.lock();

    // Step 1: provider selection
    println!("\nWelcome to the Hone configuration wizard.\n");
    println!("Step 1: Select a provider\n");
    for (i, p) in PROVIDERS.iter().enumerate() {
        println!("  {}. {}", i + 1, p.display);
    }
    println!();

    let provider = loop {
        print!("Enter number [1-{}]: ", PROVIDERS.len());
        io::stdout().flush()?;
        let choice = read_line(&mut input)?;
        match choice.trim().parse::<usize>() {
            Ok(n) if n >= 1 && n <= PROVIDERS.len() => break &PROVIDERS[n - 1],
            _ => eprintln!("  Please enter a number between 1 and {}.", PROVIDERS.len()),
        }
    };

    println!("\nSelected: {}\n", provider.display);

    // Step 2: API key (skip when not needed)
    let api_key = if provider.needs_key {
        println!("Step 2: Enter your API key");
        println!("  (Input is not masked — paste your key and press Enter)");
        println!("  Format: {}\n", provider.key_hint);
        print!("API key: ");
        io::stdout().flush()?;
        let key = read_line(&mut input)?;
        let key = key.trim().to_owned();
        if key.is_empty() {
            anyhow::bail!("API key cannot be empty for {}", provider.display);
        }
        println!("  Key recorded.\n");
        Some(key)
    } else {
        println!("Step 2: API key\n  {} — skipping.\n", provider.key_hint);
        None
    };

    // Step 3: model selection
    println!("Step 3: Select a model\n");
    for (i, m) in provider.models.iter().enumerate() {
        println!("  {}. {}", i + 1, m);
    }
    println!();

    let model = loop {
        print!(
            "Enter number [1-{}] (or type a custom model name): ",
            provider.models.len()
        );
        io::stdout().flush()?;
        let choice = read_line(&mut input)?;
        let choice = choice.trim();
        // Allow numeric selection or free-form model name.
        if let Ok(n) = choice.parse::<usize>() {
            if n >= 1 && n <= provider.models.len() {
                break provider.models[n - 1].to_owned();
            }
            eprintln!(
                "  Enter a number between 1 and {} or a model name.",
                provider.models.len()
            );
        } else if !choice.is_empty() {
            break choice.to_owned();
        } else {
            eprintln!("  Please make a selection.");
        }
    };

    println!("\nSelected model: {model}\n");

    // Step 4: update config
    let existed = std::fs::metadata(&config_path).is_ok();
    let report = save_provider(&config_path, provider, api_key.as_deref(), &model)?;

    // Step 5: success
    if let Some(note) = default_model_note(
        &config_path,
        report.default_model.as_deref(),
        provider,
        &model,
    ) {
        println!("{note}\n");
    }
    #[cfg(unix)]
    if report.mode_tightened {
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(&config_path)
            .map(|m| m.permissions().mode() & 0o777)
            .unwrap_or(0);
        println!(
            "Note: {} holds a key, so only you can read it now (mode {mode:04o}).\n",
            config_path.display()
        );
    }
    if let Some(why) = &report.still_refused {
        println!(
            "Note: hone will still refuse {}: {why}\n",
            config_path.display()
        );
    }
    if existed {
        println!(
            "Saved [provider] in {}; other settings in the file are unchanged.\n",
            config_path.display()
        );
    } else {
        println!("Created {}.\n", config_path.display());
    }
    println!("Try: hone 'hello world'\n");

    Ok(())
}

// ── TOML generation ───────────────────────────────────────────────────────────

/// The text of a new config file: the provider keys applied to an empty document.
/// (Only the tests use it now that `save_provider` edits the document in place.)
#[cfg_attr(not(test), allow(dead_code))]
fn build_toml(provider: &ProviderEntry, api_key: Option<&str>, model: &str) -> String {
    let mut doc = toml_edit::DocumentMut::new();
    // An empty document has no `provider`, so applying cannot be refused.
    let _ = apply_provider(&mut doc, provider, api_key, model);
    doc.to_string()
}

/// What `save_provider` found in the saved file.
#[derive(Debug)]
pub(crate) struct SaveReport {
    /// The top-level `default_model`, which takes precedence over `[provider] model`.
    pub default_model: Option<String>,
    /// Unix: the file held a secret and group or other users had access; those bits were cleared.
    pub mode_tightened: bool,
    /// Why `hone` would still refuse the saved file (a bad value outside `[provider]`).
    pub still_refused: Option<String>,
}

/// The model id the resolver derives from `[provider]` (it maps deepseek and openrouter to
/// the `openai:` prefix).
fn model_id(provider: &ProviderEntry, model: &str) -> String {
    let prefix = match provider.name {
        "deepseek" | "openrouter" => "openai",
        other => other,
    };
    format!("{prefix}:{model}")
}

/// The note for a top-level `default_model` that overrides the wizard's choice.
fn default_model_note(
    path: &Path,
    default_model: Option<&str>,
    provider: &ProviderEntry,
    model: &str,
) -> Option<String> {
    let dm = default_model?;
    let id = model_id(provider, model);
    (dm != id).then(|| {
        format!(
            "Note: default_model = \"{dm}\" in {} takes precedence over the model you chose; remove that line to use {id}.",
            path.display()
        )
    })
}

const FIX_HINT: &str = "fix or remove it, then run `hone configure` again";

/// 1-based line and column (in chars) of byte offset `at` in `text`.
fn line_col(text: &str, at: usize) -> (usize, usize) {
    let at = at.min(text.len());
    let before = text.get(..at).unwrap_or("");
    let line = before.matches('\n').count() + 1;
    let col = before.rsplit('\n').next().map_or(0, |l| l.chars().count()) + 1;
    (line, col)
}

/// Follow a symlink to its final target; refuse one that points at nothing.
fn resolve_target(path: &Path) -> Result<PathBuf> {
    match std::fs::symlink_metadata(path) {
        Ok(m) if m.file_type().is_symlink() => std::fs::canonicalize(path).map_err(|e| {
            if e.kind() == io::ErrorKind::NotFound {
                anyhow::anyhow!(
                    "{} is a symlink to a missing file; {FIX_HINT}",
                    path.display()
                )
            } else {
                anyhow::anyhow!(
                    "{} is a symlink that can't be followed: {e}; {FIX_HINT}",
                    path.display()
                )
            }
        }),
        _ => Ok(path.to_path_buf()),
    }
}

/// Read and check the config file. A missing or whitespace-only file is a new document.
/// The message never quotes the file's text: it holds keys and tokens. For an existing
/// regular file it also probes real writability by opening it for write (nothing is created,
/// truncated or written), so a file we can't replace is refused up front.
fn read_document(path: &Path) -> Result<toml_edit::DocumentMut> {
    // Probe real writability (owner, ACLs, immutable flag), not just the mode bits: the
    // rename would replace a file we can't write. Opening for write changes nothing.
    if let Ok(m) = std::fs::metadata(path)
        && m.is_file()
    {
        let denied = || {
            anyhow::anyhow!(
                "{} is read-only; make it writable or remove it, then run `hone configure` again",
                path.display()
            )
        };
        if m.permissions().readonly() {
            return Err(denied());
        }
        match std::fs::OpenOptions::new().write(true).open(path) {
            Ok(_) => {}
            Err(e)
                if matches!(
                    e.kind(),
                    io::ErrorKind::PermissionDenied | io::ErrorKind::ReadOnlyFilesystem
                ) =>
            {
                return Err(denied());
            }
            Err(e) => {
                return Err(
                    anyhow::Error::new(e).context(format!("failed to read {}", path.display()))
                );
            }
        }
    }
    let bytes = match std::fs::read(path) {
        Ok(b) => b,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(toml_edit::DocumentMut::new()),
        Err(e) => {
            return Err(anyhow::Error::new(e).context(format!("failed to read {}", path.display())));
        }
    };
    let text = String::from_utf8(bytes)
        .map_err(|_| anyhow::anyhow!("{} is not valid UTF-8; {FIX_HINT}", path.display()))?;
    if text.trim().is_empty() {
        return Ok(toml_edit::DocumentMut::new());
    }
    let doc = text.parse::<toml_edit::DocumentMut>().map_err(|e| {
        let (line, col) = line_col(&text, e.span().map_or(0, |s| s.start));
        anyhow::anyhow!(
            "{} is not valid TOML (line {line}, column {col}); {FIX_HINT}",
            path.display()
        )
    })?;
    match doc.get("provider") {
        None => {}
        Some(item) if item.as_table_like().is_some() => {}
        Some(_) => anyhow::bail!(
            "{} has a `provider` entry that is not a table; {FIX_HINT}",
            path.display()
        ),
    }
    Ok(doc)
}

/// Ok when the file is missing or `save_provider` would accept it.
fn check_existing(path: &Path) -> Result<()> {
    let target = resolve_target(path)?;
    // A folder without the owner-write bit can't take the temp file `save_provider` writes.
    if let Some(dir) = target.parent()
        && let Ok(m) = std::fs::metadata(dir)
        && m.is_dir()
        && m.permissions().readonly()
    {
        anyhow::bail!(
            "{} is read-only; make it writable, then run `hone configure` again",
            dir.display()
        );
    }
    read_document(&target).map(|_| ())
}

/// Set a string value in place, keeping the old value's surrounding whitespace and comment.
fn set_str(table: &mut dyn toml_edit::TableLike, key: &str, new: &str) {
    let mut v = toml_edit::value(new);
    if let Some(old) = table.get(key).and_then(|i| i.as_value())
        && let Some(nv) = v.as_value_mut()
    {
        *nv.decor_mut() = old.decor().clone();
    }
    match table.get_mut(key) {
        Some(slot) => *slot = v,
        None => {
            table.insert(key, v);
        }
    }
}

/// Change only the four provider keys; everything else stays as it was.
fn apply_provider(
    doc: &mut toml_edit::DocumentMut,
    provider: &ProviderEntry,
    api_key: Option<&str>,
    model: &str,
) -> Result<()> {
    if doc.get("provider").is_none() {
        doc.insert("provider", toml_edit::Item::Table(toml_edit::Table::new()));
    }
    set_str(provider_table(doc)?, "name", provider.name);
    match api_key {
        Some(k) if provider.needs_key => set_str(provider_table(doc)?, "api_key", k),
        _ => remove_key(doc, "api_key"),
    }
    set_str(provider_table(doc)?, "model", model);
    match provider.base_url {
        Some(u) => set_str(provider_table(doc)?, "base_url", u),
        None => remove_key(doc, "base_url"),
    }
    Ok(())
}

fn provider_table(doc: &mut toml_edit::DocumentMut) -> Result<&mut dyn toml_edit::TableLike> {
    doc.get_mut("provider")
        .and_then(|i| i.as_table_like_mut())
        .ok_or_else(|| anyhow::anyhow!("`provider` is not a table"))
}

/// Remove `key` from `[provider]`. The comment lines above it move to the next key (as
/// part of that key's leading text), or, for the last key, to the end of the previous
/// key's line group, so they stay at the end of the table. A comment on the removed key's
/// own line goes with it. Inline and dotted tables keep no such comments, so they just lose
/// the key.
fn remove_key(doc: &mut toml_edit::DocumentMut, key: &str) {
    let Some(item) = doc.get_mut("provider") else {
        return;
    };
    if let Some(t) = item.as_table_mut()
        && !t.is_dotted()
    {
        let comments: Vec<String> = t
            .key(key)
            .and_then(|k| k.leaf_decor().prefix())
            .and_then(|p| p.as_str())
            .map(|p| {
                p.lines()
                    .map(str::trim)
                    .filter(|l| l.starts_with('#'))
                    .map(str::to_owned)
                    .collect()
            })
            .unwrap_or_default();
        if !comments.is_empty() {
            let keys: Vec<String> = t.iter().map(|(k, _)| k.to_owned()).collect();
            let pos = keys.iter().position(|k| k == key);
            let block = comments.join("\n");
            if let Some(pos) = pos {
                // Plain keys only: a dotted key or a sub-table prints its text elsewhere.
                let is_plain =
                    |t: &toml_edit::Table, k: &String| t.get(k).is_some_and(|i| i.is_value());
                let next = keys[pos + 1..].iter().find(|k| is_plain(t, k)).cloned();
                let prev = keys[..pos].iter().rev().find(|k| is_plain(t, k)).cloned();
                if let Some(next) = next {
                    if let Some(mut k) = t.key_mut(&next) {
                        let old = k
                            .leaf_decor()
                            .prefix()
                            .and_then(|p| p.as_str())
                            .unwrap_or("")
                            .to_owned();
                        k.leaf_decor_mut().set_prefix(format!("{block}\n{old}"));
                    }
                } else if let Some(v) = prev
                    .and_then(|k| t.get_mut(&k))
                    .and_then(|i| i.as_value_mut())
                {
                    let old = v
                        .decor()
                        .suffix()
                        .and_then(|p| p.as_str())
                        .unwrap_or("")
                        .to_owned();
                    v.decor_mut().set_suffix(format!("{old}\n{block}"));
                }
            }
        }
    }
    if let Some(t) = item.as_table_like_mut() {
        t.remove(key);
    }
}

/// Update `[provider]` in `path` and keep the rest of the file. The new text goes to a
/// temporary file next to the target, which is then renamed over it.
fn save_provider(
    path: &Path,
    provider: &ProviderEntry,
    api_key: Option<&str>,
    model: &str,
) -> Result<SaveReport> {
    let target = resolve_target(path)?;
    let mut doc = read_document(&target)?;
    apply_provider(&mut doc, provider, api_key, model)
        .with_context(|| format!("failed to update {}", target.display()))?;
    let default_model = doc
        .get("default_model")
        .and_then(|i| i.as_str())
        .map(str::to_owned);
    let text = doc.to_string();

    // Unix: a file holding a secret must not stay readable by group or other users.
    #[cfg(unix)]
    let tightened_mode = {
        use std::os::unix::fs::PermissionsExt;
        let has_secret = |table: &str, key: &str| {
            doc.get(table)
                .and_then(|t| t.as_table_like())
                .and_then(|t| t.get(key))
                .and_then(|v| v.as_str())
                .is_some_and(|v| !v.is_empty())
        };
        let mode = std::fs::metadata(&target)
            .ok()
            .map(|m| m.permissions().mode() & 0o777);
        match mode {
            Some(m)
                if m & 0o077 != 0
                    && (has_secret("provider", "api_key")
                        || has_secret("server", "auth_token")) =>
            {
                Some(m & !0o077)
            }
            _ => None,
        }
    };
    #[cfg(not(unix))]
    let tightened_mode: Option<u32> = None;

    write_atomically(&target, text.as_bytes(), tightened_mode)?;
    Ok(SaveReport {
        default_model,
        mode_tightened: tightened_mode.is_some(),
        still_refused: still_refused(&target, &text),
    })
}

/// Load `text` the way `hone` does (user layer only, no environment); the reason when that
/// fails. Resolver warnings are ignored. The reason is the same text `hone` prints at start-up
/// (key names and offending ids); parser messages are cut at the first line and first quote.
fn still_refused(target: &Path, text: &str) -> Option<String> {
    let layer = match hone_config::resolve::ConfigLayer::from_toml(target, text) {
        Ok(l) => l,
        Err(e) => return Some(reason_of(e)),
    };
    hone_config::resolve::resolve(Some(&layer), None, None, &|_| None)
        .err()
        .map(reason_of)
}

fn reason_of(e: hone_config::ConfigError) -> String {
    let full = match e {
        hone_config::ConfigError::InvalidField { reason, .. } => reason,
        other => other.to_string(),
    };
    let line = full.lines().next().unwrap_or("");
    line.split('"').next().unwrap_or("").trim_end().to_owned()
}

/// Write `bytes` to `target` through a temp file in the same folder plus a rename. An
/// existing file keeps its mode; a new one is created `0600` (it holds an API key).
fn write_atomically(target: &Path, bytes: &[u8], mode: Option<u32>) -> Result<()> {
    let dir = match target.parent() {
        Some(p) if !p.as_os_str().is_empty() => p.to_path_buf(),
        _ => PathBuf::from("."),
    };
    std::fs::create_dir_all(&dir)
        .with_context(|| format!("failed to create config dir {}", dir.display()))?;
    #[cfg_attr(not(unix), allow(unused_mut))]
    let mut existing_perms = std::fs::metadata(target).ok().map(|m| m.permissions());
    #[cfg(unix)]
    if let Some(m) = mode {
        use std::os::unix::fs::PermissionsExt;
        existing_perms = Some(std::fs::Permissions::from_mode(m));
    }
    #[cfg(not(unix))]
    let _ = mode;
    let name = target
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| "config.toml".to_owned());
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.subsec_nanos());
    let tmp = dir.join(format!(".{name}.hone-tmp-{}-{nanos}", std::process::id()));

    let mut opts = std::fs::OpenOptions::new();
    opts.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    let fail = |e: io::Error| {
        anyhow::Error::new(e).context(format!("failed to write config to {}", target.display()))
    };
    // Nothing to clean up when the open fails: this run created no file.
    let mut f = opts.open(&tmp).map_err(fail)?;
    let result = (|| -> io::Result<()> {
        f.write_all(bytes)?;
        f.flush()?;
        if let Some(perms) = existing_perms {
            f.set_permissions(perms)?;
        }
        f.sync_all()?;
        std::fs::rename(&tmp, target)
    })();
    drop(f);
    if let Err(e) = result {
        let _ = std::fs::remove_file(&tmp);
        return Err(fail(e));
    }
    Ok(())
}

// ── Config path ───────────────────────────────────────────────────────────────

fn config_path() -> Result<PathBuf> {
    let home = std::env::var("HOME").context("HOME env var not set")?;
    Ok(PathBuf::from(home).join(".config/hone/config.toml"))
}

// ── I/O helper ────────────────────────────────────────────────────────────────

fn read_line(input: &mut impl BufRead) -> Result<String> {
    let mut buf = String::new();
    input
        .read_line(&mut buf)
        .context("failed to read from stdin")?;
    Ok(buf)
}

// ── Tests ─────────────────────────────────────────────────────────────────────

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn build_toml_anthropic() {
        let p = &PROVIDERS[0]; // anthropic
        let toml = build_toml(p, Some("sk-ant-test"), "claude-sonnet-4-5");
        assert!(toml.contains("[provider]"));
        assert!(toml.contains(r#"name = "anthropic""#));
        assert!(toml.contains(r#"api_key = "sk-ant-test""#));
        assert!(toml.contains(r#"model = "claude-sonnet-4-5""#));
        // anthropic has no base_url
        assert!(!toml.contains("base_url"));
    }

    #[test]
    fn build_toml_deepseek_includes_base_url() {
        let p = &PROVIDERS[2]; // deepseek
        let toml = build_toml(p, Some("sk-ds"), "deepseek-chat");
        assert!(toml.contains("base_url"));
        assert!(toml.contains("deepseek.com"));
    }

    #[test]
    fn build_toml_ollama_no_key() {
        let p = &PROVIDERS[4]; // ollama
        let toml = build_toml(p, None, "llama3.2");
        assert!(!toml.contains("api_key"));
        assert!(toml.contains("ollama"));
    }

    // ---- build_toml output is read by the strict loader / resolver (C15) --------------
    //
    // These replace the `WizardConfig::parse` / `unquote` tests: the line parser is removed
    // and `hone_config::resolve` is the only reader.

    use hone_config::resolve::{ConfigLayer, ModelSource, resolve};

    fn resolve_user(raw: &str) -> hone_config::resolve::Effective {
        let layer = ConfigLayer::from_toml("/home/u/.config/hone/config.toml", raw)
            .unwrap_or_else(|e| panic!("wizard output must load: {e}\n{raw}"));
        resolve(Some(&layer), None, None, &|_: &str| None)
            .unwrap_or_else(|e| panic!("wizard output must resolve: {e}\n{raw}"))
    }

    #[test]
    fn wizard_output_for_every_provider_loads_without_warnings_and_implies_its_model() {
        let key = format!("sk-{}", "fixture0123456789");
        for (p, expected_prefix) in PROVIDERS.iter().zip([
            "anthropic:",
            "openai:",
            "openai:",
            "openai:",
            "ollama:",
            "claude-cli:",
        ]) {
            let model = p.models[0];
            let key_opt = p.needs_key.then_some(key.as_str());
            let raw = build_toml(p, key_opt, model);
            let e = resolve_user(&raw);
            assert!(e.warnings.is_empty(), "{}: {:?}", p.name, e.warnings);
            let choice = e.model.as_ref().unwrap_or_else(|| panic!("{}: implied model", p.name));
            assert_eq!(choice.model.as_str(), format!("{expected_prefix}{model}"), "{}", p.name);
            assert!(matches!(choice.source, ModelSource::Wizard { .. }), "{}", p.name);
        }
    }

    #[test]
    fn wizard_anthropic_output_fills_the_anthropic_key_and_model() {
        let key = format!("sk-ant-{}", "fixture0123456789");
        let e = resolve_user(&build_toml(&PROVIDERS[0], Some(&key), "claude-sonnet-4-5"));
        assert_eq!(e.anthropic.api_key.as_deref(), Some(key.as_str()));
        assert_eq!(e.anthropic.default_model, "claude-sonnet-4-5");
        assert_eq!(e.openai.api_key, None);
        assert_eq!(e.anthropic.base_url, None);
    }

    #[test]
    fn wizard_deepseek_output_fills_the_openai_slot_with_the_deepseek_endpoint() {
        let key = format!("sk-{}", "fixture0123456789");
        let e = resolve_user(&build_toml(&PROVIDERS[2], Some(&key), "deepseek-chat"));
        assert_eq!(e.openai.api_key.as_deref(), Some(key.as_str()));
        assert_eq!(e.openai.base_url.as_deref(), Some("https://api.deepseek.com"));
        assert_eq!(e.openai.default_model, "deepseek-chat");
    }

    #[test]
    fn wizard_ollama_output_sets_the_ollama_model_and_url_without_a_key() {
        let e = resolve_user(&build_toml(&PROVIDERS[4], None, "qwen2.5-coder"));
        assert_eq!(e.ollama.default_model, "qwen2.5-coder");
        assert_eq!(e.ollama.base_url.as_deref(), Some("http://localhost:11434"));
        assert_eq!(e.anthropic.api_key, None);
        assert_eq!(e.openai.api_key, None);
    }

    #[test]
    fn wizard_output_with_a_quote_in_the_key_still_round_trips() {
        // The old line parser could not read escaped quotes; the TOML reader can.
        let key = format!("sk-{}\"quoted", "fixture");
        let e = resolve_user(&build_toml(&PROVIDERS[1], Some(&key), "gpt-4o"));
        assert_eq!(e.openai.api_key.as_deref(), Some(key.as_str()));
    }
}

// ── save_provider / check_existing (docs/plans/configure-keeps-config-spec.md) ─────────

#[cfg(test)]
mod save_tests {
    use super::*;
    use hone_config::resolve::{ConfigLayer, resolve};
    use std::path::Path;

    fn prov(name: &str) -> &'static ProviderEntry {
        PROVIDERS
            .iter()
            .find(|p| p.name == name)
            .unwrap_or_else(|| panic!("no provider {name}"))
    }

    fn key() -> String {
        format!("sk-{}", "fixture0123456789")
    }

    fn load(path: &Path) -> hone_config::resolve::Effective {
        let raw = std::fs::read_to_string(path).unwrap();
        let layer = ConfigLayer::from_toml(path, &raw)
            .unwrap_or_else(|e| panic!("saved file must load: {e}\n{raw}"));
        resolve(Some(&layer), None, None, &|_: &str| None)
            .unwrap_or_else(|e| panic!("saved file must resolve: {e}\n{raw}"))
    }

    fn names(dir: &Path) -> Vec<String> {
        let mut v: Vec<String> = std::fs::read_dir(dir)
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        v.sort();
        v
    }

    fn value(text: &str) -> toml::Value {
        text.parse::<toml::Value>().unwrap()
    }

    // Case 1
    #[test]
    fn new_file_creates_parents_loads_and_reports_no_default_model() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("a").join("b").join("config.toml");
        let k = key();

        let report =
            save_provider(&path, prov("anthropic"), Some(&k), "claude-sonnet-4-5").unwrap();

        assert_eq!(report.default_model, None);
        let e = load(&path);
        assert_eq!(
            e.model.unwrap().model.as_str(),
            "anthropic:claude-sonnet-4-5"
        );
        assert_eq!(e.anthropic.api_key.as_deref(), Some(k.as_str()));
    }

    #[cfg(unix)]
    #[test]
    fn new_file_has_mode_0600() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("sub").join("config.toml");

        save_provider(&path, prov("openai"), Some(&key()), "gpt-4o").unwrap();

        let mode = std::fs::metadata(&path).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600);
    }

    // Case 2
    const RICH: &str = r#"# my hone config
fallback_models = ["anthropic:claude-haiku-4-5"]

[mcp]
# projects I trust
trusted_projects = ["/work/proj-a", "/work/proj-b"]

[[routing]]
task = "file_read"
model = "anthropic:claude-haiku-4-5"

[[routing]]
task = "multi_file_edit"
model = "anthropic:claude-sonnet-4-5"

[pricing."anthropic:claude-sonnet-4-5"]
input_per_million = 3.0
output_per_million = 15.0

[provider]
name = "ollama"
model = "llama3.2"
base_url = "http://localhost:11434"

[server]
auth_token = "tok-fixture-0123456789"

[budget]
daily_limit_usd = 5.0

[providers.ollama]
base_url = "http://box:11434"
"#;

    fn outside_provider(text: &str) -> Vec<String> {
        let mut inside = false;
        let mut out = Vec::new();
        for l in text.lines() {
            let t = l.trim();
            if t.starts_with('[') {
                inside = t == "[provider]";
            }
            if !inside {
                out.push(l.to_owned());
            }
        }
        out
    }

    #[test]
    fn existing_file_keeps_every_other_line_in_order_and_still_loads() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");
        std::fs::write(&path, RICH).unwrap();
        let before = load(&path);
        assert_eq!(before.mcp_trusted_projects.len(), 2, "test premise");

        let k = key();
        save_provider(&path, prov("anthropic"), Some(&k), "claude-opus-4-5").unwrap();

        let after_text = std::fs::read_to_string(&path).unwrap();
        // Every line outside [provider] survives, in the same order (subsequence check).
        let mut rest = after_text.lines();
        for want in outside_provider(RICH) {
            assert!(
                rest.any(|l| l == want),
                "line lost or reordered: {want:?}\n{after_text}"
            );
        }
        // Structure: the document minus `provider` is equal.
        let mut a = value(RICH);
        let mut b = value(&after_text);
        a.as_table_mut().unwrap().remove("provider");
        b.as_table_mut().unwrap().remove("provider");
        assert_eq!(a, b);
        // And it still loads, with the same trusted projects.
        let after = load(&path);
        assert_eq!(after.mcp_trusted_projects, before.mcp_trusted_projects);
        assert_eq!(after.anthropic.api_key.as_deref(), Some(k.as_str()));
    }

    // Case 3
    #[test]
    fn switching_from_ollama_to_anthropic_adds_the_key_and_drops_base_url() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");
        std::fs::write(&path, build_toml(prov("ollama"), None, "llama3.2")).unwrap();
        let k = key();

        save_provider(&path, prov("anthropic"), Some(&k), "claude-sonnet-4-5").unwrap();

        let v = value(&std::fs::read_to_string(&path).unwrap());
        let p = v["provider"].as_table().unwrap();
        assert_eq!(p["name"].as_str(), Some("anthropic"));
        assert_eq!(p["api_key"].as_str(), Some(k.as_str()));
        assert!(!p.contains_key("base_url"), "{p:?}");
    }

    #[test]
    fn switching_from_anthropic_to_ollama_drops_the_key_and_adds_base_url() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");
        std::fs::write(
            &path,
            build_toml(prov("anthropic"), Some(&key()), "claude-sonnet-4-5"),
        )
        .unwrap();

        save_provider(&path, prov("ollama"), None, "qwen2.5-coder").unwrap();

        let text = std::fs::read_to_string(&path).unwrap();
        assert!(!text.contains(&key()), "old key left behind: {text}");
        let v = value(&text);
        let p = v["provider"].as_table().unwrap();
        assert_eq!(p["name"].as_str(), Some("ollama"));
        assert_eq!(p["model"].as_str(), Some("qwen2.5-coder"));
        assert_eq!(p["base_url"].as_str(), Some("http://localhost:11434"));
        assert!(!p.contains_key("api_key"), "{p:?}");
        assert_eq!(load(&path).ollama.default_model, "qwen2.5-coder");
    }

    // Case 4: the loader rejects unknown keys in [provider], so this one is checked
    // textually and with toml::Value, not by loading.
    #[test]
    fn comment_and_extra_key_inside_provider_are_kept() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");
        std::fs::write(
            &path,
            "[provider]\n# keep this comment\nname = \"openai\"\nmodel = \"gpt-4o\"\nnote_to_self = \"keep me\"\n",
        )
        .unwrap();

        save_provider(&path, prov("anthropic"), Some(&key()), "claude-sonnet-4-5").unwrap();

        let text = std::fs::read_to_string(&path).unwrap();
        assert!(text.contains("# keep this comment"), "{text}");
        assert!(text.contains("note_to_self = \"keep me\""), "{text}");
        let v = value(&text);
        assert_eq!(v["provider"]["name"].as_str(), Some("anthropic"));
        assert_eq!(v["provider"]["note_to_self"].as_str(), Some("keep me"));
    }

    // Case 5
    #[test]
    fn inline_table_provider_is_updated_in_place_and_loads() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");
        std::fs::write(
            &path,
            "provider = { name = \"openai\", model = \"gpt-4o\" }\n[mcp]\ntrusted_projects = [\"/work/x\"]\n",
        )
        .unwrap();

        save_provider(&path, prov("anthropic"), Some(&key()), "claude-sonnet-4-5").unwrap();

        let e = load(&path);
        assert_eq!(
            e.model.unwrap().model.as_str(),
            "anthropic:claude-sonnet-4-5"
        );
        assert_eq!(e.mcp_trusted_projects.len(), 1);
        let v = value(&std::fs::read_to_string(&path).unwrap());
        assert_eq!(v["provider"]["name"].as_str(), Some("anthropic"));
    }

    #[test]
    fn dotted_key_provider_is_updated_in_place_and_loads() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");
        std::fs::write(
            &path,
            "provider.name = \"openai\"\nprovider.model = \"gpt-4o\"\n[mcp]\ntrusted_projects = [\"/work/x\"]\n",
        )
        .unwrap();

        save_provider(&path, prov("ollama"), None, "llama3.2").unwrap();

        let e = load(&path);
        assert_eq!(e.model.unwrap().model.as_str(), "ollama:llama3.2");
        assert_eq!(e.mcp_trusted_projects.len(), 1);
    }

    // Case 6
    #[test]
    fn empty_and_whitespace_only_files_are_treated_as_new() {
        for body in ["", "  \n\t\n"] {
            let dir = tempfile::tempdir().unwrap();
            let path = dir.path().join("config.toml");
            std::fs::write(&path, body).unwrap();
            check_existing(&path).unwrap();

            let r = save_provider(&path, prov("openai"), Some(&key()), "gpt-4o").unwrap();

            assert_eq!(r.default_model, None);
            assert_eq!(load(&path).openai.default_model, "gpt-4o");
        }
    }

    // Case 7
    #[test]
    fn invalid_toml_is_refused_with_path_line_and_column_and_no_file_text() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");
        let secret = format!("sk-{}", "leakcheck0123456789");
        let body = format!("[provider]\nname = \"openai\"\napi_key = {secret}\n");
        std::fs::write(&path, &body).unwrap();

        let e1 = check_existing(&path).expect_err("check_existing must refuse");
        let e2 = save_provider(&path, prov("anthropic"), Some(&key()), "claude-sonnet-4-5")
            .expect_err("save_provider must refuse");

        for e in [e1, e2] {
            let msg = format!("{e:#}");
            assert!(msg.contains(&path.display().to_string()), "{msg}");
            assert!(msg.contains("line 3"), "{msg}");
            assert!(msg.contains("column"), "{msg}");
            assert!(!msg.contains(&secret), "message quotes the file: {msg}");
            assert!(!msg.contains("api_key"), "message quotes the file: {msg}");
        }
        assert_eq!(std::fs::read(&path).unwrap(), body.as_bytes());
    }

    // Case 8
    #[test]
    fn non_utf8_file_is_refused_and_unchanged() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");
        let body: &[u8] = b"[provider]\nname = \"\xff\"\n";
        std::fs::write(&path, body).unwrap();

        assert!(check_existing(&path).is_err());
        assert!(save_provider(&path, prov("openai"), Some(&key()), "gpt-4o").is_err());
        assert_eq!(std::fs::read(&path).unwrap(), body);
    }

    // Case 9
    #[test]
    fn provider_that_is_not_a_table_is_refused_and_unchanged() {
        for body in ["provider = \"x\"\n", "[[provider]]\nname = \"openai\"\n"] {
            let dir = tempfile::tempdir().unwrap();
            let path = dir.path().join("config.toml");
            std::fs::write(&path, body).unwrap();

            assert!(check_existing(&path).is_err(), "{body}");
            assert!(
                save_provider(&path, prov("openai"), Some(&key()), "gpt-4o").is_err(),
                "{body}"
            );
            assert_eq!(std::fs::read(&path).unwrap(), body.as_bytes());
        }
    }

    // Case 10
    #[test]
    fn directory_at_the_path_is_an_error_naming_it() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");
        std::fs::create_dir(&path).unwrap();

        let e1 = check_existing(&path).expect_err("check");
        let e2 = save_provider(&path, prov("openai"), Some(&key()), "gpt-4o").expect_err("save");

        assert!(format!("{e1:#}").contains(&path.display().to_string()));
        assert!(format!("{e2:#}").contains(&path.display().to_string()));
        assert!(path.is_dir());
    }

    // Case 11
    #[cfg(unix)]
    #[test]
    fn symlink_stays_a_link_and_the_target_gets_the_update() {
        let dir = tempfile::tempdir().unwrap();
        let real_dir = dir.path().join("dotfiles");
        std::fs::create_dir(&real_dir).unwrap();
        let target = real_dir.join("config.toml");
        std::fs::write(&target, RICH).unwrap();
        let link = dir.path().join("config.toml");
        std::os::unix::fs::symlink(&target, &link).unwrap();

        save_provider(&link, prov("anthropic"), Some(&key()), "claude-opus-4-5").unwrap();

        assert!(
            std::fs::symlink_metadata(&link)
                .unwrap()
                .file_type()
                .is_symlink(),
            "the link was replaced by a file"
        );
        let text = std::fs::read_to_string(&target).unwrap();
        assert!(text.contains("trusted_projects"), "{text}");
        assert!(text.contains("claude-opus-4-5"), "{text}");
        assert_eq!(load(&target).mcp_trusted_projects.len(), 2);
    }

    #[cfg(unix)]
    #[test]
    fn symlink_to_a_missing_file_is_refused_and_nothing_is_created() {
        let dir = tempfile::tempdir().unwrap();
        let missing = dir.path().join("elsewhere").join("config.toml");
        let link = dir.path().join("config.toml");
        std::os::unix::fs::symlink(&missing, &link).unwrap();

        let e1 = check_existing(&link).expect_err("check");
        let e2 = save_provider(&link, prov("openai"), Some(&key()), "gpt-4o").expect_err("save");

        assert!(format!("{e1:#}").contains("symlink"), "{e1:#}");
        assert!(format!("{e2:#}").contains("symlink"), "{e2:#}");
        assert!(!missing.exists());
        assert!(!missing.parent().unwrap().exists());
        assert!(
            std::fs::symlink_metadata(&link)
                .unwrap()
                .file_type()
                .is_symlink()
        );
    }

    // Case 12
    #[cfg(unix)]
    #[test]
    fn existing_file_keeps_its_mode() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");
        std::fs::write(
            &path,
            "# no secrets here\n[mcp]\ntrusted_projects = [\"/work/x\"]\n",
        )
        .unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o640)).unwrap();

        let r = save_provider(&path, prov("ollama"), None, "llama3.2").unwrap();

        let mode = std::fs::metadata(&path).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o640);
        assert!(!r.mode_tightened);
    }

    // Case 13
    #[test]
    fn default_model_is_kept_and_reported() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");
        std::fs::write(&path, "default_model = \"ollama:qwen2.5-coder\"\n").unwrap();

        let r = save_provider(&path, prov("anthropic"), Some(&key()), "claude-sonnet-4-5").unwrap();

        assert_eq!(r.default_model.as_deref(), Some("ollama:qwen2.5-coder"));
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(
            text.contains("default_model = \"ollama:qwen2.5-coder\""),
            "{text}"
        );
    }

    // Case 14
    #[test]
    fn no_temporary_file_is_left_after_a_save_or_a_refused_save() {
        let dir = tempfile::tempdir().unwrap();
        let ok = dir.path().join("config.toml");
        std::fs::write(&ok, RICH).unwrap();
        save_provider(&ok, prov("openai"), Some(&key()), "gpt-4o").unwrap();
        assert_eq!(names(dir.path()), vec!["config.toml"]);

        let bad_dir = tempfile::tempdir().unwrap();
        let bad = bad_dir.path().join("config.toml");
        std::fs::write(&bad, "provider = \"x\"\n").unwrap();
        let _ = save_provider(&bad, prov("openai"), Some(&key()), "gpt-4o");
        assert_eq!(names(bad_dir.path()), vec!["config.toml"]);

        let new_dir = tempfile::tempdir().unwrap();
        let fresh = new_dir.path().join("config.toml");
        save_provider(&fresh, prov("ollama"), None, "llama3.2").unwrap();
        assert_eq!(names(new_dir.path()), vec!["config.toml"]);
    }

    // ---- review round 1 (spec cases 15-21) -----------------------------------------------

    // Case 15
    #[test]
    fn model_id_uses_the_resolvers_prefix_map() {
        assert_eq!(model_id(prov("anthropic"), "m"), "anthropic:m");
        assert_eq!(model_id(prov("openai"), "m"), "openai:m");
        assert_eq!(model_id(prov("deepseek"), "m"), "openai:m");
        assert_eq!(model_id(prov("openrouter"), "m"), "openai:m");
        assert_eq!(model_id(prov("ollama"), "m"), "ollama:m");
        assert_eq!(model_id(prov("claude-cli"), "m"), "claude-cli:m");
    }

    #[test]
    fn default_model_note_is_none_without_a_default_or_when_it_equals_the_choice() {
        let path = Path::new("/home/u/.config/hone/config.toml");
        let p = prov("deepseek");
        assert_eq!(default_model_note(path, None, p, "deepseek-chat"), None);
        assert_eq!(
            default_model_note(path, Some("openai:deepseek-chat"), p, "deepseek-chat"),
            None
        );
    }

    #[test]
    fn default_model_note_names_the_path_the_value_and_the_resolver_id() {
        let path = Path::new("/home/u/.config/hone/config.toml");
        let note = default_model_note(
            path,
            Some("ollama:qwen2.5-coder"),
            prov("deepseek"),
            "deepseek-chat",
        )
        .expect("a different default_model needs a note");
        assert!(note.contains("/home/u/.config/hone/config.toml"), "{note}");
        assert!(note.contains("ollama:qwen2.5-coder"), "{note}");
        assert!(note.contains("takes precedence"), "{note}");
        assert!(note.contains("openai:deepseek-chat"), "{note}");
        assert!(!note.contains("deepseek:deepseek-chat"), "{note}");
    }

    // Case 16
    #[test]
    fn comment_above_a_removed_api_key_stays() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");
        let k = key();
        std::fs::write(
            &path,
            format!(
                "[provider]\nname = \"anthropic\"\n# rotate in March\napi_key = \"{k}\"  # work\nmodel = \"c\"\n"
            ),
        )
        .unwrap();

        save_provider(&path, prov("ollama"), None, "llama3.2").unwrap();

        let text = std::fs::read_to_string(&path).unwrap();
        assert!(text.contains("# rotate in March"), "{text}");
        assert!(!text.contains(&k), "{text}");
        assert_eq!(load(&path).ollama.default_model, "llama3.2");
    }

    #[test]
    fn comment_above_a_removed_last_base_url_stays() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");
        std::fs::write(
            &path,
            "[provider]\nname = \"ollama\"\nmodel = \"llama3.2\"\n# my box, not localhost\nbase_url = \"http://localhost:11434\"\n",
        )
        .unwrap();

        save_provider(&path, prov("anthropic"), Some(&key()), "claude-sonnet-4-5").unwrap();

        let text = std::fs::read_to_string(&path).unwrap();
        assert!(text.contains("# my box, not localhost"), "{text}");
        assert!(!text.contains("base_url"), "{text}");
        assert_eq!(
            load(&path).model.unwrap().model.as_str(),
            "anthropic:claude-sonnet-4-5"
        );
    }

    // Case 17
    #[cfg(unix)]
    fn mode_of(path: &Path) -> u32 {
        use std::os::unix::fs::PermissionsExt;
        std::fs::metadata(path).unwrap().permissions().mode() & 0o777
    }

    #[cfg(unix)]
    fn set_mode(path: &Path, mode: u32) {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode)).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn a_0644_file_saved_with_an_api_key_becomes_0600_and_reports_it() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");
        std::fs::write(&path, RICH).unwrap();
        set_mode(&path, 0o644);

        let r = save_provider(&path, prov("anthropic"), Some(&key()), "claude-opus-4-5").unwrap();

        assert_eq!(mode_of(&path), 0o600);
        assert!(r.mode_tightened);
    }

    #[cfg(unix)]
    #[test]
    fn a_0644_file_with_a_server_token_saved_for_ollama_becomes_0600() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");
        std::fs::write(&path, "[server]\nauth_token = \"tok-fixture-0123456789\"\n").unwrap();
        set_mode(&path, 0o644);

        let r = save_provider(&path, prov("ollama"), None, "llama3.2").unwrap();

        assert_eq!(mode_of(&path), 0o600);
        assert!(r.mode_tightened);
    }

    #[cfg(unix)]
    #[test]
    fn a_0644_file_without_any_secret_stays_0644() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");
        std::fs::write(&path, "# no secrets here\n").unwrap();
        set_mode(&path, 0o644);

        let r = save_provider(&path, prov("ollama"), None, "llama3.2").unwrap();

        assert_eq!(mode_of(&path), 0o644);
        assert!(!r.mode_tightened);
    }

    #[cfg(unix)]
    #[test]
    fn a_0640_file_with_a_key_becomes_0600_and_reports_it() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");
        std::fs::write(&path, RICH).unwrap();
        set_mode(&path, 0o640);

        let r = save_provider(&path, prov("openai"), Some(&key()), "gpt-4o").unwrap();

        assert_eq!(mode_of(&path), 0o600);
        assert!(r.mode_tightened);
    }

    #[cfg(unix)]
    #[test]
    fn a_0600_file_with_a_key_stays_0600_and_is_not_reported_as_tightened() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");
        std::fs::write(&path, RICH).unwrap();
        set_mode(&path, 0o600);

        let r = save_provider(&path, prov("openai"), Some(&key()), "gpt-4o").unwrap();

        assert_eq!(mode_of(&path), 0o600);
        assert!(!r.mode_tightened);
    }

    // Case 18 (the `readonly()` pre-check refuses 0444 even for root).
    #[cfg(unix)]
    #[test]
    fn a_read_only_file_is_refused_and_left_unchanged() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");
        std::fs::write(&path, RICH).unwrap();
        set_mode(&path, 0o444);

        let e1 = check_existing(&path).expect_err("check");
        let e2 = save_provider(&path, prov("openai"), Some(&key()), "gpt-4o").expect_err("save");

        for e in [e1, e2] {
            let msg = format!("{e:#}");
            assert!(msg.contains("read-only"), "{msg}");
            assert!(msg.contains(&path.display().to_string()), "{msg}");
        }
        assert_eq!(std::fs::read(&path).unwrap(), RICH.as_bytes());
        assert_eq!(mode_of(&path), 0o444);
    }

    // Case 19
    #[cfg(unix)]
    #[test]
    fn a_symlink_loop_is_refused_without_saying_missing() {
        let dir = tempfile::tempdir().unwrap();
        let a = dir.path().join("a.toml");
        let b = dir.path().join("b.toml");
        std::os::unix::fs::symlink(&b, &a).unwrap();
        std::os::unix::fs::symlink(&a, &b).unwrap();

        let e1 = check_existing(&a).expect_err("check");
        let e2 = save_provider(&a, prov("openai"), Some(&key()), "gpt-4o").expect_err("save");

        for e in [e1, e2] {
            let msg = format!("{e:#}");
            assert!(msg.contains(&a.display().to_string()), "{msg}");
            assert!(!msg.contains("missing"), "{msg}");
        }
        assert!(
            std::fs::symlink_metadata(&a)
                .unwrap()
                .file_type()
                .is_symlink()
        );
    }

    // Case 20. Restores the folder's mode even when an assertion fails. As root a read-only
    // folder still accepts writes, so the tests probe for that and return early.
    #[cfg(unix)]
    struct RestoreMode(std::path::PathBuf);
    #[cfg(unix)]
    impl Drop for RestoreMode {
        fn drop(&mut self) {
            set_mode(&self.0, 0o755);
        }
    }

    /// True when the (read-only) folder still accepts a new file, as it does for root. The
    /// probe is removed again.
    #[cfg(unix)]
    fn folder_still_writable(dir: &Path) -> bool {
        let probe = dir.join("probe");
        match std::fs::File::create(&probe) {
            Ok(_) => {
                let _ = std::fs::remove_file(&probe);
                true
            }
            Err(_) => false,
        }
    }

    #[cfg(unix)]
    #[test]
    fn a_failed_write_returns_err_and_leaves_no_temp_file_and_the_target_unchanged() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");
        std::fs::write(&path, RICH).unwrap();
        let _restore = RestoreMode(dir.path().to_path_buf());
        set_mode(dir.path(), 0o555);
        if folder_still_writable(dir.path()) {
            return;
        }

        let res = save_provider(&path, prov("openai"), Some(&key()), "gpt-4o");

        set_mode(dir.path(), 0o755);
        assert!(res.is_err(), "writing into a read-only folder must fail");
        assert_eq!(std::fs::read(&path).unwrap(), RICH.as_bytes());
        assert_eq!(names(dir.path()), vec!["config.toml"]);
    }

    // Case 21
    #[test]
    fn still_refused_is_none_for_a_file_that_loads() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");
        std::fs::write(&path, RICH).unwrap();

        let r = save_provider(&path, prov("anthropic"), Some(&key()), "claude-opus-4-5").unwrap();

        assert_eq!(r.still_refused, None);
    }

    #[test]
    fn still_refused_names_a_bad_value_outside_provider_and_the_save_succeeds() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");
        std::fs::write(&path, "[budget]\ndaily_limit_usd = -1.0\n").unwrap();

        let r = save_provider(&path, prov("ollama"), None, "llama3.2").unwrap();

        let why = r.still_refused.expect("hone would refuse this file");
        assert!(why.contains("budget"), "{why}");
        assert!(std::fs::read_to_string(&path).unwrap().contains("llama3.2"));
    }

    #[test]
    fn still_refused_names_an_unknown_key_inside_provider_and_the_save_succeeds() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");
        std::fs::write(&path, "[provider]\nnote_to_self = \"keep me\"\n").unwrap();

        let r = save_provider(&path, prov("ollama"), None, "llama3.2").unwrap();

        let why = r.still_refused.expect("hone would refuse an unknown key");
        assert!(why.contains("note_to_self"), "{why}");
        assert!(!why.contains("keep me"), "{why}");
    }

    // Case 22
    #[cfg(unix)]
    #[test]
    fn check_existing_refuses_a_file_in_a_read_only_folder_naming_the_folder() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");
        std::fs::write(&path, RICH).unwrap();
        let _restore = RestoreMode(dir.path().to_path_buf());
        set_mode(dir.path(), 0o555);
        if folder_still_writable(dir.path()) {
            return;
        }

        let e = check_existing(&path).expect_err("a read-only folder must be refused up front");

        let msg = format!("{e:#}");
        assert!(msg.contains(&dir.path().display().to_string()), "{msg}");
        assert!(msg.contains("read-only"), "{msg}");
        set_mode(dir.path(), 0o755);
        assert_eq!(std::fs::read(&path).unwrap(), RICH.as_bytes());
    }

    // Case 23: `sub` is an unknown field for the loader, so the file is checked as text and
    // with toml::Value, not loaded.
    #[test]
    fn comment_above_a_removed_key_stays_when_a_dotted_key_follows() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");
        let k = key();
        std::fs::write(
            &path,
            format!(
                "[provider]\nname = \"anthropic\"\n# rotate in March\napi_key = \"{k}\"\nsub.x = 1\nmodel = \"c\"\n"
            ),
        )
        .unwrap();

        save_provider(&path, prov("ollama"), None, "llama3.2").unwrap();

        let text = std::fs::read_to_string(&path).unwrap();
        assert!(text.contains("# rotate in March"), "{text}");
        assert!(!text.contains(&k), "{text}");
        let v = value(&text);
        assert_eq!(v["provider"]["sub"]["x"].as_integer(), Some(1), "{text}");
        assert_eq!(v["provider"]["name"].as_str(), Some("ollama"));
    }
}
