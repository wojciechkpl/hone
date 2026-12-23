//! A6 (docs/plans/honed-models-spec.md): `ServerModels` and its use in `AppState`.

#![allow(clippy::expect_used, clippy::unwrap_used, clippy::panic)]

use hone_config::resolve::ConfigLayer;
use hone_server::{AppState, ServerModels};

const PATH: &str = "/test/config.toml";
const FALLBACK: &str = "anthropic:claude-sonnet-4-6";

fn layer(toml: &str) -> ConfigLayer {
    ConfigLayer::from_toml(PATH, toml).expect("parse")
}

fn models(toml: &str, env: &[(&str, &str)]) -> ServerModels {
    let l = layer(toml);
    let env = env
        .iter()
        .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
        .collect::<Vec<_>>();
    ServerModels::from_user_config(Some(&l), &move |k| {
        env.iter().find(|(n, _)| n == k).map(|(_, v)| v.clone())
    })
    .expect("from_user_config")
}

#[test]
fn no_file_gives_todays_default_and_no_notes_when_the_key_is_set() {
    let m = ServerModels::from_user_config(None, &|k| {
        (k == "ANTHROPIC_API_KEY").then(|| "sk-a".to_owned())
    })
    .expect("ok");
    assert_eq!(m.default_model.as_str(), FALLBACK);
    assert!(m.notes.is_empty(), "{:?}", m.notes);
}

#[test]
fn default_equals_from_user_config_with_no_file() {
    let d = ServerModels::default();
    assert_eq!(d.default_model.as_str(), FALLBACK);
}

#[test]
fn ollama_default_model_is_used_and_noted() {
    let m = models("default_model = \"ollama:qwen3.8:27b\"\n", &[]);
    assert_eq!(m.default_model.as_str(), "ollama:qwen3.8:27b");
    assert!(
        m.notes.contains(&format!(
            "honed: default model ollama:qwen3.8:27b (from {PATH})"
        )),
        "{:?}",
        m.notes
    );
}

#[test]
fn openai_and_anthropic_default_models_are_used() {
    for id in ["openai:gpt-4o", "anthropic:claude-opus-5-5"] {
        let m = models(&format!("default_model = \"{id}\"\n"), &[]);
        assert_eq!(m.default_model.as_str(), id);
    }
}

#[test]
fn wizard_provider_model_is_used_when_there_is_no_default_model() {
    let m = models("[provider]\nname = \"ollama\"\nmodel = \"llama3.2\"\n", &[]);
    assert_eq!(m.default_model.as_str(), "ollama:llama3.2");
    assert!(
        m.notes.contains(&format!(
            "honed: default model ollama:llama3.2 (from {PATH})"
        )),
        "{:?}",
        m.notes
    );
}

#[test]
fn default_model_wins_over_the_wizard_model() {
    let m = models(
        "default_model = \"openai:gpt-4o\"\n[provider]\nname = \"ollama\"\nmodel = \"llama3.2\"\n",
        &[],
    );
    assert_eq!(m.default_model.as_str(), "openai:gpt-4o");
}

#[test]
fn cli_default_models_fall_back_with_the_refusal_note() {
    for id in ["claude-cli:sonnet", "gemini-cli:pro"] {
        let m = models(&format!("default_model = \"{id}\"\n"), &[]);
        assert_eq!(m.default_model.as_str(), FALLBACK, "{id}");
        let want = format!(
            "honed: warning: {PATH}: default_model {id} can't run in honed (it runs its own tools); using {FALLBACK}"
        );
        assert!(m.notes.contains(&want), "{id}: {:?}", m.notes);
    }
}

#[test]
fn a_resolver_warning_becomes_a_note() {
    // `[budget] daily_limit_usd` is parsed but not applied, so the resolver warns.
    let m = models("[budget]\ndaily_limit_usd = 5.0\n", &[]);
    assert!(!m.effective.warnings.is_empty(), "test premise: a warning");
    for w in &m.effective.warnings {
        let want = format!("honed: warning: {}: {}", w.path.display(), w.message);
        assert!(m.notes.contains(&want), "{want} not in {:?}", m.notes);
    }
}

#[test]
fn a_bad_user_file_is_an_error() {
    let l = layer("default_model = \"nonsense\"\n");
    assert!(ServerModels::from_user_config(Some(&l), &|_| None).is_err());
}

#[test]
fn effective_carries_the_resolved_provider_settings() {
    let m = models(
        "[providers.ollama]\nbase_url = \"http://gpu:11434\"\n",
        &[("ANTHROPIC_API_KEY", "sk-a")],
    );
    assert_eq!(
        m.effective.ollama.base_url.as_deref(),
        Some("http://gpu:11434")
    );
    assert_eq!(m.effective.anthropic.api_key.as_deref(), Some("sk-a"));
}

#[test]
fn with_models_sets_provider_key_from_a_custom_api_key_env() {
    let m = models(
        "[providers.anthropic]\napi_key_env = \"MY_ANTHROPIC\"\n",
        &[("MY_ANTHROPIC", "sk-custom")],
    );
    let state = AppState::new(None).with_models(m);
    assert_eq!(state.provider_key.as_deref(), Some("sk-custom"));
}

#[test]
fn with_provider_key_overrides_the_key_from_with_models() {
    let m = models(
        "[providers.anthropic]\napi_key_env = \"MY_ANTHROPIC\"\n",
        &[("MY_ANTHROPIC", "sk-custom")],
    );
    let state = AppState::new(None)
        .with_models(m)
        .with_provider_key(Some("sk-override".into()));
    assert_eq!(state.provider_key.as_deref(), Some("sk-override"));
    let m2 = models("", &[("ANTHROPIC_API_KEY", "sk-x")]);
    let cleared = AppState::new(None).with_models(m2).with_provider_key(None);
    assert_eq!(cleared.provider_key, None);
}

#[test]
fn with_models_stores_the_models_in_state() {
    let m = models("default_model = \"ollama:m1\"\n", &[]);
    let state = AppState::new(None).with_models(m);
    assert_eq!(state.models.default_model.as_str(), "ollama:m1");
}

#[test]
fn every_constructor_starts_with_the_default_models() {
    let state = AppState::new(None);
    assert_eq!(state.models.default_model.as_str(), FALLBACK);
}

// ---- A6 review: start-up warning when the default model's key is missing ----

fn missing_key_note(model: &str, var: &str) -> String {
    format!(
        "honed: warning: default model {model} needs {var}, which isn't set in honed's environment"
    )
}

fn has_needs_note(m: &ServerModels) -> bool {
    m.notes.iter().any(|n| n.contains(" needs "))
}

#[test]
fn builtin_default_without_any_key_warns_about_anthropic_api_key() {
    let m = ServerModels::from_user_config(None, &|_| None).expect("ok");
    assert_eq!(m.default_model.as_str(), FALLBACK);
    assert!(
        m.notes
            .contains(&missing_key_note(FALLBACK, "ANTHROPIC_API_KEY")),
        "{:?}",
        m.notes
    );
}

#[test]
fn anthropic_default_without_key_warns_naming_the_default_variable() {
    let m = models("default_model = \"anthropic:claude-opus-5-5\"\n", &[]);
    assert!(
        m.notes.contains(&missing_key_note(
            "anthropic:claude-opus-5-5",
            "ANTHROPIC_API_KEY"
        )),
        "{:?}",
        m.notes
    );
}

#[test]
fn openai_default_without_key_warns_naming_openai_api_key() {
    let m = models("default_model = \"openai:gpt-4o\"\n", &[]);
    assert!(
        m.notes
            .contains(&missing_key_note("openai:gpt-4o", "OPENAI_API_KEY")),
        "{:?}",
        m.notes
    );
}

#[test]
fn the_warning_names_a_custom_api_key_env() {
    let m = models(
        "default_model = \"openai:gpt-4o\"\n[providers.openai]\napi_key_env = \"MY_OPENAI\"\n",
        &[("OPENAI_API_KEY", "sk-not-the-one")],
    );
    assert!(
        m.notes
            .contains(&missing_key_note("openai:gpt-4o", "MY_OPENAI")),
        "{:?}",
        m.notes
    );
}

#[test]
fn no_missing_key_warning_when_the_key_is_set() {
    let a = models(
        "default_model = \"anthropic:claude-opus-5-5\"\n",
        &[("ANTHROPIC_API_KEY", "sk-a")],
    );
    let o = models(
        "default_model = \"openai:gpt-4o\"\n",
        &[("OPENAI_API_KEY", "sk-o")],
    );
    assert!(!has_needs_note(&a), "{:?}", a.notes);
    assert!(!has_needs_note(&o), "{:?}", o.notes);
}

#[test]
fn no_missing_key_warning_for_an_ollama_default() {
    let m = models("default_model = \"ollama:qwen3.8:27b\"\n", &[]);
    assert!(!has_needs_note(&m), "{:?}", m.notes);
}

// ---- A6 review: api_key_env is always honoured ----

fn provider_for_err(state: &AppState, model: &str) -> String {
    match state.provider_for(&hone_proto::ModelId::new(model)) {
        Ok(_) => panic!("expected an error for {model}"),
        Err(e) => e,
    }
}

#[test]
fn with_models_unset_custom_variable_never_falls_back_to_the_process_key() {
    let m = models(
        "[providers.anthropic]\napi_key_env = \"HONE_ANTHROPIC_KEY\"\n",
        &[("ANTHROPIC_API_KEY", "sk-should-not-be-used")],
    );
    // `AppState::new` read ANTHROPIC_API_KEY from the process; model that here.
    let state = AppState::new(None)
        .with_provider_key(Some("sk-should-not-be-used".into()))
        .with_models(m);
    assert_eq!(state.provider_key, None);
    assert_eq!(
        provider_for_err(&state, "anthropic:x"),
        "HONE_ANTHROPIC_KEY is not configured on this server."
    );
}

#[test]
fn with_models_empty_anthropic_key_is_not_configured() {
    let m = models("", &[("ANTHROPIC_API_KEY", "")]);
    assert_eq!(m.effective.anthropic.api_key, None, "test premise");
    let state = AppState::new(None)
        .with_provider_key(Some("sk-from-process".into()))
        .with_models(m);
    assert_eq!(
        provider_for_err(&state, "anthropic:x"),
        "ANTHROPIC_API_KEY is not configured on this server."
    );
}

#[test]
fn with_provider_key_after_with_models_still_overrides_even_when_unset() {
    let m = models(
        "[providers.anthropic]\napi_key_env = \"HONE_ANTHROPIC_KEY\"\n",
        &[],
    );
    let state = AppState::new(None)
        .with_models(m)
        .with_provider_key(Some("sk-override".into()));
    assert_eq!(state.provider_key.as_deref(), Some("sk-override"));
    assert!(
        state
            .provider_for(&hone_proto::ModelId::new("anthropic:x"))
            .is_ok()
    );
}
