//! Shared harness for the P0-B (token calibration) tests: a provider that reports a
//! prompt token count equal to `ratio x` Hone's own cl100k estimate of the request it
//! received, and an `AgentHandle` builder. Compiles against today's API only.
#![allow(dead_code, clippy::expect_used, clippy::unwrap_used, clippy::panic)]

use std::pin::Pin;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use futures::{Stream, stream};
use hone_core::{AgentConfig, AgentHandle, AgentMode, RetryConfig, estimate_text_tokens};
use hone_proto::{
    AgentEvent, Message, ModelId, ModelInfo, PricingEntry, ProviderEvent, ProviderHealth,
    TokenUsage, ToolApprovalPolicy,
};
use hone_providers::{CompletionRequest, ModelProvider, ProviderError};
use hone_sandbox::NullSandbox;
use hone_tools::ToolRegistry;
use serde_json::Value;
use tokio::sync::mpsc;

pub const MODEL: &str = "mock:test";

/// Hone's estimate of a request: the cl100k count of every message's text (the
/// agent in these tests offers no tools, so no schemas are added).
pub fn estimate(messages: &[Message]) -> u32 {
    messages
        .iter()
        .map(|m| estimate_text_tokens(&m.content.as_text()))
        .sum()
}

/// What a scripted call reports back.
pub enum Report {
    /// Prompt tokens = ceil(estimate x ratio).
    Ratio(f32),
    /// A usage event with these exact values.
    Exact(TokenUsage),
    /// No usage event at all.
    Nothing,
    /// `ModelFallback` to `fallback`, then usage = ceil(estimate x ratio).
    FallbackRatio { fallback: &'static str, ratio: f32 },
}

pub type Script = Box<dyn Fn(usize, &CompletionRequest) -> Report + Send + Sync>;

pub struct Calib {
    script: Script,
    own_tools: bool,
    n: AtomicUsize,
    pub requests: Mutex<Vec<CompletionRequest>>,
}

impl Calib {
    pub fn new(script: Script) -> Arc<Self> {
        Arc::new(Self {
            script,
            own_tools: false,
            n: AtomicUsize::new(0),
            requests: Mutex::new(Vec::new()),
        })
    }
    /// Every call reports `ratio` x the estimate.
    pub fn constant(ratio: f32) -> Arc<Self> {
        Self::new(Box::new(move |_, _| Report::Ratio(ratio)))
    }
    /// Call `i` reports `ratios[i]` (the last one repeats).
    pub fn sequence(ratios: Vec<f32>) -> Arc<Self> {
        Self::new(Box::new(move |i, _| {
            Report::Ratio(ratios[i.min(ratios.len() - 1)])
        }))
    }
    pub fn runs_own_tools(ratio: f32) -> Arc<Self> {
        Arc::new(Self {
            script: Box::new(move |_, _| Report::Ratio(ratio)),
            own_tools: true,
            n: AtomicUsize::new(0),
            requests: Mutex::new(Vec::new()),
        })
    }
    pub fn last_request(&self) -> CompletionRequest {
        self.requests
            .lock()
            .unwrap()
            .last()
            .cloned()
            .expect("a request")
    }
}

#[async_trait]
impl ModelProvider for Calib {
    fn id(&self) -> &str {
        "calib"
    }
    fn display_name(&self) -> &str {
        "Calib"
    }
    fn supported_models(&self) -> Vec<ModelInfo> {
        vec![ModelInfo {
            id: ModelId::new(MODEL),
            display_name: "Test".to_owned(),
            context_length: 128_000,
            supports_tools: true,
            supports_streaming: true,
        }]
    }
    async fn complete(
        &self,
        r: CompletionRequest,
    ) -> Result<Pin<Box<dyn Stream<Item = ProviderEvent> + Send>>, ProviderError> {
        let i = self.n.fetch_add(1, Ordering::SeqCst);
        let est = estimate(&r.messages);
        let report = (self.script)(i, &r);
        self.requests.lock().unwrap().push(r);
        let usage = |ratio: f32| {
            ProviderEvent::Usage(TokenUsage {
                input: (est as f32 * ratio).ceil() as u32,
                output: 5,
                ..Default::default()
            })
        };
        let mut events = vec![];
        match report {
            Report::Ratio(x) => {
                events.push(ProviderEvent::Token { text: "ok".into() });
                events.push(usage(x));
            }
            Report::Exact(u) => {
                events.push(ProviderEvent::Token { text: "ok".into() });
                events.push(ProviderEvent::Usage(u));
            }
            Report::Nothing => events.push(ProviderEvent::Token { text: "ok".into() }),
            Report::FallbackRatio { fallback, ratio } => {
                events.push(ProviderEvent::ModelFallback {
                    requested: MODEL.to_owned(),
                    fallback: fallback.to_owned(),
                    reason: "test".to_owned(),
                });
                events.push(ProviderEvent::Token { text: "ok".into() });
                events.push(usage(ratio));
            }
        }
        events.push(ProviderEvent::Done);
        Ok(Box::pin(stream::iter(events)))
    }
    fn estimate_tokens(&self, _m: &[Message]) -> u32 {
        5
    }
    async fn health(&self) -> ProviderHealth {
        ProviderHealth::Healthy
    }
    fn runs_own_tools(&self) -> bool {
        self.own_tools
    }
}

pub fn agent_config(model: &str, provider: Arc<Calib>) -> AgentConfig {
    AgentConfig {
        provider,
        tools: ToolRegistry::new(),
        sandbox: Arc::new(NullSandbox),
        sandbox_policy: Arc::new(hone_sandbox::SandboxPolicy::permissive()),
        system_prompt: "You are a test assistant.".to_owned(),
        model: ModelId::new(model),
        max_tokens: None,
        temperature: None,
        budget_limit: None,
        pricing: PricingEntry {
            model: ModelId::new(model),
            input_per_million: 0.0,
            output_per_million: 0.0,
            cache_read_per_million: None,
            cache_creation_per_million: None,
            long_prompt: None,
        },
        working_dir: std::path::PathBuf::from("."),
        memory_store: None,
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
    }
}

pub struct Rig {
    pub h: AgentHandle,
    pub provider: Arc<Calib>,
}

pub fn spawn(provider: Arc<Calib>) -> Rig {
    let h = AgentHandle::spawn(agent_config(MODEL, Arc::clone(&provider)));
    Rig { h, provider }
}

/// About `tokens` tokens (at least) of distinct messages of roughly 300 tokens each.
pub fn filler(tag: &str, tokens: u32) -> Vec<Message> {
    let mut out = Vec::new();
    let mut total = 0u32;
    let mut i = 0usize;
    while total < tokens {
        let text: String = (0..100).map(|j| format!("{tag}{i}x{j} ")).collect();
        total += estimate_text_tokens(&text);
        out.push(if i % 2 == 0 {
            Message::user(text)
        } else {
            Message::assistant(text)
        });
        i += 1;
    }
    out
}

impl Rig {
    /// Grow the stored history to about `target` estimated tokens.
    pub async fn fill_to(&self, tag: &str, target: u32) {
        let have = estimate(&self.h.get_messages().await);
        if have < target {
            self.h.load_history(filler(tag, target - have)).await;
        }
    }

    /// Run one turn; returns every `ContextAssembled` receipt of it as JSON.
    pub async fn turn(&self, input: &str) -> Vec<Value> {
        let (tx, mut rx) = mpsc::channel::<AgentEvent>(4096);
        self.h.run_turn(input, tx).await.expect("turn");
        let mut receipts = vec![];
        while let Ok(e) = rx.try_recv() {
            if let AgentEvent::ContextAssembled { receipt } = e {
                receipts.push(serde_json::to_value(&receipt).unwrap());
            }
        }
        receipts
    }

    /// Tokens of the non-system messages of the last request the provider got.
    pub fn sent_history_tokens(&self) -> u32 {
        let req = self.provider.last_request();
        estimate(
            &req.messages
                .iter()
                .filter(|m| !matches!(m.role, hone_proto::Role::System))
                .cloned()
                .collect::<Vec<_>>(),
        )
    }

    pub fn emergency_in_last_request(&self) -> bool {
        self.provider
            .last_request()
            .messages
            .iter()
            .any(|m| m.content.as_text().contains("CONTEXT NEARLY FULL"))
    }
}

/// The `token_ratio` of a receipt (JSON), or a failure naming the missing key.
pub fn ratio(receipt: &Value) -> f64 {
    receipt["token_ratio"]
        .as_f64()
        .unwrap_or_else(|| panic!("receipt has no numeric `token_ratio` (B4): {receipt}"))
}

pub fn assert_close(got: f64, want: f64, tol: f64, what: &str) {
    assert!(
        (got - want).abs() <= tol,
        "{what}: got {got}, want {want} +- {tol}"
    );
}
