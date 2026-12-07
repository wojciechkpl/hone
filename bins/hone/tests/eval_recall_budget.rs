#![cfg(unix)]
#![allow(clippy::expect_used, clippy::unwrap_used, clippy::panic)]
//! K10 of `docs/plans/recall-token-budget-2026-12.md`: the `hone-eval` runner's recaller
//! strategy id (in the run manifest) includes `max_tokens` among its params, so two profiles
//! that differ only in `[memory] max_tokens` have different recaller `params_sha256`.
//! The params are `{"top_k", "exclude_kinds", "max_tokens"}` (hashed with the canonical,
//! key-sorted JSON used by the other ids).

use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::sync::Arc;

use async_trait::async_trait;
use futures::{Stream, stream};
use hone_core::{Agent, AgentConfig, AgentMode, RetryConfig};
use hone_eval::tasks::TasksFile;
use hone_eval::{AgentBuild, AgentBuilder, EvalOptions, EvalRunner};
use hone_proto::{
    Message, ModelId, ModelInfo, PricingEntry, ProviderEvent, ProviderHealth, ToolApprovalPolicy,
    canonical_json_sha256,
};
use hone_providers::{CompletionRequest, ModelProvider, ProviderError};
use hone_sandbox::NullSandbox;
use hone_tools::ToolRegistry;
use serde_json::{Value, json};

struct Quiet;

#[async_trait]
impl ModelProvider for Quiet {
    fn id(&self) -> &str {
        "quiet"
    }
    fn display_name(&self) -> &str {
        "Quiet"
    }
    fn supported_models(&self) -> Vec<ModelInfo> {
        vec![ModelInfo {
            id: ModelId::new("mock:test"),
            display_name: "t".to_owned(),
            context_length: 128_000,
            supports_tools: true,
            supports_streaming: true,
        }]
    }
    async fn complete(
        &self,
        _r: CompletionRequest,
    ) -> Result<Pin<Box<dyn Stream<Item = ProviderEvent> + Send>>, ProviderError> {
        Ok(Box::pin(stream::iter(vec![
            ProviderEvent::Token {
                text: "done".to_owned(),
            },
            ProviderEvent::Done,
        ])))
    }
    fn estimate_tokens(&self, _m: &[Message]) -> u32 {
        5
    }
    async fn health(&self) -> ProviderHealth {
        ProviderHealth::Healthy
    }
}

fn agent_for(b: &AgentBuild) -> Agent {
    Agent::new(AgentConfig {
        provider: Arc::new(Quiet),
        tools: ToolRegistry::builder().build(),
        sandbox: Arc::new(NullSandbox),
        sandbox_policy: Arc::new(hone_sandbox::SandboxPolicy::permissive()),
        system_prompt: "eval".to_owned(),
        model: ModelId::new("mock:test"),
        max_tokens: None,
        temperature: None,
        budget_limit: None,
        pricing: PricingEntry {
            model: ModelId::new("mock:test"),
            input_per_million: 0.0,
            output_per_million: 0.0,
            cache_read_per_million: None,
            cache_creation_per_million: None,
            long_prompt: None,
        },
        working_dir: b.workdir.clone(),
        memory_store: Some(b.memory.clone()),
        retry_config: RetryConfig::default(),
        index: None,
        inject_context: false,
        skeleton_strategy: Default::default(),
        egress_log: None,
        approval_policy: ToolApprovalPolicy::Auto,
        step_rx: None,
        hooks: None,
        skills: None,
        embedder: None,
        mode: AgentMode::Build,
        policy: None,
    })
}

const TASKS: &str = r#"
[[tasks]]
id = "noop"
prompt = "say done"
success_check = "true"
working_dir = "proj"
timeout_secs = 30
"#;

const SMALL: &str = "\n[profiles.small.memory]\nmax_tokens = 500\n";

async fn manifest(extra: &str) -> Value {
    let tmp = tempfile::tempdir().unwrap();
    let root = std::fs::canonicalize(tmp.path()).unwrap();
    let (base, out): (PathBuf, PathBuf) = (root.join("evals"), root.join("out"));
    std::fs::create_dir_all(base.join("proj")).unwrap();
    std::fs::write(base.join("proj/data.txt"), "x\n").unwrap();
    std::fs::create_dir_all(&out).unwrap();
    let tasks = TasksFile::from_toml_str("tasks.toml", &format!("{TASKS}{extra}"))
        .unwrap_or_else(|e| panic!("{e}"));
    let b: AgentBuilder = Arc::new(|b: AgentBuild| Ok(agent_for(&b)));
    let run = EvalRunner::with_builder(tasks, base, "mock:default", b)
        .run(&EvalOptions {
            out_dir: out,
            ..Default::default()
        })
        .await
        .unwrap();
    let p: &Path = &run.join("manifest.json");
    serde_json::from_str(&std::fs::read_to_string(p).unwrap()).unwrap()
}

fn recaller_hash(m: &Value, profile: &str) -> String {
    m["profiles"]
        .as_array()
        .unwrap()
        .iter()
        .find(|p| p["name"] == profile)
        .unwrap_or_else(|| panic!("no profile {profile}"))["strategies"]
        .as_array()
        .unwrap()
        .iter()
        .find(|s| s["slot"] == "recaller")
        .expect("a recaller id")["params_sha256"]
        .as_str()
        .unwrap()
        .to_owned()
}

#[tokio::test]
async fn test_k10_the_recaller_id_params_should_include_the_default_max_tokens() {
    let m = manifest("").await;
    assert_eq!(
        recaller_hash(&m, "default"),
        canonical_json_sha256(
            &json!({ "top_k": 5, "exclude_kinds": ["outcome"], "max_tokens": 2000 })
        )
    );
}

#[tokio::test]
async fn test_k10_a_profile_with_its_own_max_tokens_should_hash_differently() {
    let m = manifest(SMALL).await;
    assert_eq!(
        recaller_hash(&m, "small"),
        canonical_json_sha256(
            &json!({ "top_k": 5, "exclude_kinds": ["outcome"], "max_tokens": 500 })
        )
    );
    assert_ne!(recaller_hash(&m, "small"), recaller_hash(&m, "default"));
}
