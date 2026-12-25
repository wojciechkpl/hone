#![allow(clippy::expect_used, clippy::unwrap_used, clippy::panic)]
//! docs/plans/debug-redact-spec.md: `Debug` output hides secrets in hone-config's types
//! (1-4 of the spec table) and in the containers that hold them.

use std::collections::HashMap;

use hone_config::resolve::{ConfigLayer, ProviderSettings, resolve};
use hone_config::{McpConfig, McpServerConfig, ServerConfig, WizardProviderConfig};

const SECRET: &str = "sk-test-SECRET-1234";

/// `{:?}` and `{:#?}` of `v` must not contain the secret and must contain `<redacted>`.
fn assert_hidden<T: std::fmt::Debug>(v: &T) {
    for (kind, s) in [("{:?}", format!("{v:?}")), ("{:#?}", format!("{v:#?}"))] {
        assert!(!s.contains(SECRET), "{kind} leaks the secret: {s}");
        assert!(s.contains("<redacted>"), "{kind} has no <redacted>: {s}");
    }
}

fn settings(key: Option<&str>) -> ProviderSettings {
    ProviderSettings {
        api_key: key.map(str::to_owned),
        api_key_env: Some("MY_KEY_VAR".to_owned()),
        base_url: Some("http://proxy.local:8080".to_owned()),
        default_model: "claude-test-model".to_owned(),
    }
}

// -- 1. ProviderSettings --------------------------------------------------------------------

#[test]
fn provider_settings_debug_hides_the_key_and_keeps_other_fields() {
    let s = settings(Some(SECRET));
    assert_hidden(&s);
    for kind in [format!("{s:?}"), format!("{s:#?}")] {
        assert!(kind.contains("ProviderSettings"), "{kind}");
        assert!(kind.contains("api_key: Some(<redacted>)"), "{kind}");
        assert!(kind.contains("MY_KEY_VAR"), "{kind}");
        assert!(kind.contains("http://proxy.local:8080"), "{kind}");
        assert!(kind.contains("claude-test-model"), "{kind}");
    }
}

#[test]
fn provider_settings_debug_prints_none_as_none() {
    let s = settings(None);
    for out in [format!("{s:?}"), format!("{s:#?}")] {
        assert!(out.contains("api_key: None"), "{out}");
        assert!(!out.contains("<redacted>"), "{out}");
    }
}

#[test]
fn provider_settings_equality_still_compares_the_real_key() {
    assert_ne!(settings(Some("key-a")), settings(Some("key-b")));
    assert_ne!(settings(Some("key-a")), settings(None));
    assert_eq!(settings(Some("key-a")), settings(Some("key-a")));
}

// -- 2. WizardProviderConfig ----------------------------------------------------------------

fn wizard(key: Option<&str>) -> WizardProviderConfig {
    WizardProviderConfig {
        name: Some("openai".to_owned()),
        api_key: key.map(str::to_owned),
        model: Some("gpt-test-model".to_owned()),
        base_url: Some("http://wizard.local/v1".to_owned()),
    }
}

#[test]
fn wizard_provider_debug_hides_the_key_and_keeps_other_fields() {
    let w = wizard(Some(SECRET));
    assert_hidden(&w);
    for out in [format!("{w:?}"), format!("{w:#?}")] {
        assert!(out.contains("WizardProviderConfig"), "{out}");
        assert!(out.contains("api_key: Some(<redacted>)"), "{out}");
        assert!(out.contains("gpt-test-model"), "{out}");
        assert!(out.contains("http://wizard.local/v1"), "{out}");
    }
}

#[test]
fn wizard_provider_debug_prints_none_as_none() {
    let out = format!("{:?}", wizard(None));
    assert!(out.contains("api_key: None"), "{out}");
}

#[test]
fn wizard_provider_serialization_still_writes_the_real_key() {
    let json = serde_json::to_string(&wizard(Some(SECRET))).unwrap();
    assert!(json.contains(SECRET), "{json}");
    let toml = toml::to_string(&wizard(Some(SECRET))).unwrap();
    assert!(toml.contains(SECRET), "{toml}");
}

#[test]
fn wizard_provider_equality_still_compares_the_real_key() {
    assert_ne!(wizard(Some("a")), wizard(Some("b")));
}

// -- 3. ServerConfig ------------------------------------------------------------------------

fn server(token: Option<&str>) -> ServerConfig {
    ServerConfig {
        host: "127.0.0.1".to_owned(),
        port: 4317,
        auth_token: token.map(str::to_owned),
    }
}

#[test]
fn server_config_debug_hides_the_token_and_keeps_other_fields() {
    let s = server(Some(SECRET));
    assert_hidden(&s);
    for out in [format!("{s:?}"), format!("{s:#?}")] {
        assert!(out.contains("ServerConfig"), "{out}");
        assert!(out.contains("auth_token: Some(<redacted>)"), "{out}");
        assert!(out.contains("127.0.0.1"), "{out}");
        assert!(out.contains("4317"), "{out}");
    }
}

#[test]
fn server_config_debug_prints_none_as_none() {
    let out = format!("{:?}", server(None));
    assert!(out.contains("auth_token: None"), "{out}");
}

#[test]
fn server_config_serialization_and_equality_use_the_real_token() {
    let json = serde_json::to_string(&server(Some(SECRET))).unwrap();
    assert!(json.contains(SECRET), "{json}");
    assert_ne!(server(Some("a")), server(Some("b")));
}

// -- 4. McpServerConfig ---------------------------------------------------------------------

fn mcp_server() -> McpServerConfig {
    serde_json::from_str(&format!(
        r#"{{"command":"npx","args":["-y","some-mcp"],"env":{{"GITHUB_TOKEN":"{SECRET}","OTHER":"visible-value-xyz"}}}}"#
    ))
    .unwrap()
}

#[test]
fn mcp_server_debug_keeps_env_names_and_hides_every_value() {
    let m = mcp_server();
    for out in [format!("{m:?}"), format!("{m:#?}")] {
        assert!(!out.contains(SECRET), "{out}");
        assert!(!out.contains("visible-value-xyz"), "{out}");
        assert!(out.contains("GITHUB_TOKEN"), "{out}");
        assert!(out.contains("OTHER"), "{out}");
        assert!(out.contains("<redacted>"), "{out}");
        assert!(out.contains("McpServerConfig"), "{out}");
        assert!(out.contains("npx"), "{out}");
        assert!(out.contains("some-mcp"), "{out}");
        assert!(out.contains("timeout_ms"), "{out}");
    }
}

#[test]
fn mcp_server_debug_prints_env_values_as_bare_redacted() {
    let m: McpServerConfig =
        serde_json::from_str(r#"{"command":"x","env":{"GITHUB_TOKEN":"abc"}}"#).unwrap();
    let out = format!("{m:?}");
    assert!(
        out.contains(r#"env: {"GITHUB_TOKEN": <redacted>}"#),
        "{out}"
    );
}

#[test]
fn mcp_server_with_an_empty_env_prints_an_empty_map() {
    let m: McpServerConfig = serde_json::from_str(r#"{"command":"x"}"#).unwrap();
    let out = format!("{m:?}");
    assert!(out.contains("env: {}"), "{out}");
}

#[test]
fn mcp_server_serialization_and_equality_use_the_real_values() {
    let json = serde_json::to_string(&mcp_server()).unwrap();
    assert!(json.contains(SECRET), "{json}");
    let mut other = mcp_server();
    other.env = HashMap::from([("GITHUB_TOKEN".to_owned(), "different".to_owned())]);
    assert_ne!(mcp_server(), other);
}

// -- containers -----------------------------------------------------------------------------

#[test]
fn effective_debug_hides_keys_resolved_from_the_environment() {
    let eff = resolve(None, None, None, &|k| {
        (k == "ANTHROPIC_API_KEY").then(|| SECRET.to_owned())
    })
    .unwrap();
    assert_eq!(
        eff.anthropic.api_key.as_deref(),
        Some(SECRET),
        "test premise"
    );
    assert_hidden(&eff);
    let out = format!("{eff:?}");
    assert!(out.contains("Effective"), "{out}");
    assert!(out.contains("ANTHROPIC_API_KEY"), "{out}");
}

#[test]
fn parsed_config_file_debug_hides_wizard_key_and_server_token() {
    let layer = ConfigLayer::from_toml(
        "/test/config.toml",
        &format!(
            "[provider]\nname = \"openai\"\napi_key = \"{SECRET}\"\nmodel = \"m\"\n[server]\nauth_token = \"{SECRET}\"\n"
        ),
    )
    .unwrap();
    assert_hidden(&layer.config);
    for out in [
        format!("{:?}", layer.config),
        format!("{:#?}", layer.config),
    ] {
        assert!(out.contains("api_key: Some(<redacted>)"), "{out}");
        assert!(out.contains("auth_token: Some(<redacted>)"), "{out}");
    }
}

#[test]
fn mcp_config_debug_hides_env_values_but_keeps_server_names() {
    let cfg: McpConfig = serde_json::from_str(&format!(
        r#"{{"mcpServers":{{"github":{{"command":"npx","env":{{"GITHUB_TOKEN":"{SECRET}"}}}}}}}}"#
    ))
    .unwrap();
    for out in [format!("{cfg:?}"), format!("{cfg:#?}")] {
        assert!(!out.contains(SECRET), "{out}");
        assert!(out.contains("github"), "{out}");
        assert!(out.contains("GITHUB_TOKEN"), "{out}");
        assert!(out.contains("<redacted>"), "{out}");
    }
}
