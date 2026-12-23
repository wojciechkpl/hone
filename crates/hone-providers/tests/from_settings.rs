//! A6 (docs/plans/honed-models-spec.md): `hone_providers::from_settings`, the provider helpers
//! the `hone` CLI and `honed` share.

#![allow(clippy::expect_used, clippy::unwrap_used, clippy::panic)]

use hone_config::resolve::{ConfigLayer, Effective, resolve};
use hone_proto::ModelId;
use hone_providers::from_settings::{
    ApiProviderError, DEFAULT_OLLAMA_URL, anthropic_provider, api_provider, ollama_base_url,
    openai_provider,
};

fn eff(toml: &str, env: &[(&str, &str)]) -> Effective {
    let layer = ConfigLayer::from_toml("/test/config.toml", toml).expect("parse");
    let env = env
        .iter()
        .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
        .collect::<Vec<_>>();
    resolve(Some(&layer), None, None, &move |k| {
        env.iter().find(|(n, _)| n == k).map(|(_, v)| v.clone())
    })
    .expect("resolve")
}

fn no_config() -> Effective {
    resolve(None, None, None, &|_| None).expect("resolve")
}

fn model(s: &str) -> ModelId {
    ModelId::new(s)
}

#[test]
fn default_ollama_url_is_localhost_11434() {
    assert_eq!(DEFAULT_OLLAMA_URL, "http://localhost:11434");
}

#[test]
fn ollama_base_url_without_config_is_the_default() {
    assert_eq!(ollama_base_url(&no_config()), "http://localhost:11434");
}

#[test]
fn ollama_base_url_uses_the_configured_url() {
    let e = eff(
        "[providers.ollama]\nbase_url = \"http://gpu-box:11434\"\n",
        &[],
    );
    assert_eq!(ollama_base_url(&e), "http://gpu-box:11434");
}

#[test]
fn ollama_base_url_removes_trailing_slashes() {
    let e = eff(
        "[providers.ollama]\nbase_url = \"http://gpu-box:11434//\"\n",
        &[],
    );
    assert_eq!(ollama_base_url(&e), "http://gpu-box:11434");
}

#[test]
fn anthropic_provider_has_the_anthropic_id() {
    let e = eff(
        "[providers.anthropic]\nbase_url = \"http://proxy.local\"\n",
        &[],
    );
    assert_eq!(anthropic_provider(&e, "k".into()).id(), "anthropic");
    assert_eq!(
        anthropic_provider(&no_config(), "k".into()).id(),
        "anthropic"
    );
}

#[test]
fn openai_provider_has_the_openai_id() {
    let e = eff(
        "[providers.openai]\nbase_url = \"http://proxy.local/v1\"\n",
        &[],
    );
    assert_eq!(openai_provider(&e, "k".into()).id(), "openai");
    assert_eq!(openai_provider(&no_config(), "k".into()).id(), "openai");
}

// `ModelProvider::id()` is a trait method.
use hone_providers::ModelProvider;

#[test]
fn api_provider_ollama_needs_no_key() {
    let p = api_provider(&model("ollama:qwen3.8:27b"), &no_config()).expect("ollama provider");
    assert_eq!(p.id(), "ollama");
}

#[test]
fn api_provider_anthropic_with_key_gives_the_anthropic_provider() {
    let e = eff("", &[("ANTHROPIC_API_KEY", "sk-a")]);
    let p = api_provider(&model("anthropic:claude-opus-5-5"), &e).expect("provider");
    assert_eq!(p.id(), "anthropic");
}

#[test]
fn api_provider_openai_with_key_gives_the_openai_provider() {
    let e = eff("", &[("OPENAI_API_KEY", "sk-o")]);
    let p = api_provider(&model("openai:gpt-4o"), &e).expect("provider");
    assert_eq!(p.id(), "openai");
}

#[test]
fn api_provider_openai_with_key_from_custom_variable_works() {
    let e = eff(
        "[providers.openai]\napi_key_env = \"MY_OPENAI\"\n",
        &[("MY_OPENAI", "sk-o")],
    );
    assert_eq!(
        api_provider(&model("openai:gpt-4o"), &e)
            .expect("provider")
            .id(),
        "openai"
    );
}

fn missing_key(e: &Effective, m: &str) -> ApiProviderError {
    match api_provider(&model(m), e) {
        Ok(_) => panic!("expected an error for {m}"),
        Err(err) => err,
    }
}

#[test]
fn missing_key_for_openai_names_the_default_variable() {
    let err = missing_key(&no_config(), "openai:gpt-4o");
    match &err {
        ApiProviderError::MissingKey { provider, env_var } => {
            assert_eq!(provider.to_string(), "openai");
            assert_eq!(env_var.to_string(), "OPENAI_API_KEY");
        }
        other => panic!("wrong variant: {other:?}"),
    }
    assert_eq!(
        err.to_string(),
        "OPENAI_API_KEY is not configured on this server."
    );
}

#[test]
fn missing_key_for_anthropic_keeps_the_run_wording() {
    let err = missing_key(&no_config(), "anthropic:claude-sonnet-4-6");
    assert_eq!(
        err.to_string(),
        "ANTHROPIC_API_KEY is not configured on this server."
    );
}

#[test]
fn missing_key_with_custom_api_key_env_names_that_variable() {
    let e = eff("[providers.openai]\napi_key_env = \"MY_OPENAI\"\n", &[]);
    let err = missing_key(&e, "openai:gpt-4o");
    match &err {
        ApiProviderError::MissingKey { env_var, .. } => {
            assert_eq!(env_var.to_string(), "MY_OPENAI")
        }
        other => panic!("wrong variant: {other:?}"),
    }
    assert_eq!(
        err.to_string(),
        "MY_OPENAI is not configured on this server."
    );
}

#[test]
fn missing_key_error_is_a_std_error() {
    fn takes_error(_: &dyn std::error::Error) {}
    let err = missing_key(&no_config(), "openai:gpt-4o");
    takes_error(&err);
}

#[test]
fn not_an_api_model_for_cli_prefixes_and_bare_ids() {
    for m in [
        "claude-cli:sonnet",
        "gemini-cli:pro",
        "claude-opus-5-5",
        "foo:bar",
    ] {
        let err = missing_key(&no_config(), m);
        assert!(
            matches!(err, ApiProviderError::NotAnApiModel { .. }),
            "{m}: {err:?}"
        );
    }
}
