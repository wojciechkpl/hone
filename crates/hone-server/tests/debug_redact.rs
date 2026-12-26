#![allow(clippy::expect_used, clippy::unwrap_used, clippy::panic)]
//! docs/plans/debug-redact-spec.md: `Debug` output hides secrets in hone-server's types
//! (5 of the spec table) and in `ServerModels`.

use hone_config::resolve::ConfigLayer;
use hone_server::ServerModels;
use hone_server::tunnel::TunnelConfig;

const SECRET: &str = "sk-test-SECRET-1234";

#[test]
fn tunnel_config_debug_hides_the_token_and_keeps_the_port() {
    let t = TunnelConfig {
        local_port: 4317,
        auth_token: SECRET.to_owned(),
    };
    for out in [format!("{t:?}"), format!("{t:#?}")] {
        assert!(!out.contains(SECRET), "{out}");
        assert!(out.contains("TunnelConfig"), "{out}");
        assert!(out.contains("auth_token: <redacted>"), "{out}");
        assert!(out.contains("local_port"), "{out}");
        assert!(out.contains("4317"), "{out}");
    }
}

#[test]
fn tunnel_config_debug_hides_an_empty_token_too() {
    let t = TunnelConfig {
        local_port: 1,
        auth_token: String::new(),
    };
    let out = format!("{t:?}");
    assert!(out.contains("auth_token: <redacted>"), "{out}");
}

#[test]
fn tunnel_config_serialization_still_writes_the_real_token() {
    let t = TunnelConfig {
        local_port: 4317,
        auth_token: SECRET.to_owned(),
    };
    let json = serde_json::to_string(&t).unwrap();
    assert!(json.contains(SECRET), "{json}");
}

#[test]
fn server_models_debug_hides_keys_from_the_environment() {
    let layer =
        ConfigLayer::from_toml("/test/config.toml", "default_model = \"openai:gpt-test\"\n")
            .unwrap();
    let m = ServerModels::from_user_config(Some(&layer), &|k| {
        (k == "OPENAI_API_KEY" || k == "ANTHROPIC_API_KEY").then(|| SECRET.to_owned())
    })
    .unwrap();
    assert_eq!(
        m.effective.openai.api_key.as_deref(),
        Some(SECRET),
        "test premise"
    );
    for out in [format!("{m:?}"), format!("{m:#?}")] {
        assert!(!out.contains(SECRET), "{out}");
        assert!(out.contains("<redacted>"), "{out}");
        assert!(out.contains("ServerModels"), "{out}");
        assert!(out.contains("openai:gpt-test"), "{out}");
    }
}
