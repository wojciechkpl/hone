//! Interactive configuration wizard for `hone configure`.
//!
//! Guides the user through provider selection, API key entry, and model
//! selection, then writes `~/.config/hone/config.toml`.
//!
//! No extra dependencies — input is read via `std::io::stdin().read_line()`.

use std::io::{self, BufRead, Write};
use std::path::PathBuf;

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

/// Run the interactive configure wizard.  Writes config to
/// `~/.config/hone/config.toml` on success.
pub fn run_wizard() -> Result<()> {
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

    // Step 4: write config
    let config_path = config_path()?;
    if let Some(parent) = config_path.parent() {
        std::fs::create_dir_all(parent)
            .with_context(|| format!("failed to create config dir {}", parent.display()))?;
    }

    let toml = build_toml(provider, api_key.as_deref(), &model);
    std::fs::write(&config_path, &toml)
        .with_context(|| format!("failed to write config to {}", config_path.display()))?;

    // Step 5: success
    println!("Step 4: Configuration saved to {}\n", config_path.display());
    println!("Configuration saved! Try: hone 'hello world'\n");

    Ok(())
}

// ── TOML generation ───────────────────────────────────────────────────────────

fn build_toml(provider: &ProviderEntry, api_key: Option<&str>, model: &str) -> String {
    let mut out = String::new();

    out.push_str("[provider]\n");
    out.push_str(&format!("name = {:?}\n", provider.name));

    if let Some(key) = api_key {
        out.push_str(&format!("api_key = {:?}\n", key));
    }

    out.push_str(&format!("model = {:?}\n", model));

    if let Some(url) = provider.base_url {
        out.push('\n');
        out.push_str(&format!("base_url = {:?}\n", url));
    }

    out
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
        let layer = ConfigLayer::from_toml(&path.display().to_string(), &raw)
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
        std::fs::write(&path, RICH).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o640)).unwrap();

        save_provider(&path, prov("openai"), Some(&key()), "gpt-4o").unwrap();

        let mode = std::fs::metadata(&path).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o640);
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
}
