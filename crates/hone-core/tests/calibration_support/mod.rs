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
    fallbacks: Vec<ModelId>,
    n: AtomicUsize,
    pub requests: Mutex<Vec<CompletionRequest>>,
}

impl Calib {
    pub fn new(script: Script) -> Arc<Self> {
        Arc::new(Self {
            script,
            own_tools: false,
            fallbacks: vec![],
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
            fallbacks: vec![],
            n: AtomicUsize::new(0),
            requests: Mutex::new(Vec::new()),
        })
    }
    /// Like `new`, with `fallbacks` as the provider's `fallback_models`.
    pub fn with_fallbacks(script: Script, fallbacks: Vec<&str>) -> Arc<Self> {
        Arc::new(Self {
            script,
            own_tools: false,
            fallbacks: fallbacks.into_iter().map(ModelId::new).collect(),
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
    fn fallback_models(&self, _model: &ModelId) -> Vec<ModelId> {
        self.fallbacks.clone()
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

// ---- Counting tool-call arguments, the way a server does --------------------------------

/// Tokens of a message list counting text, tool-call names and tool-call arguments
/// (what a server's tokenizer sees), without going through Hone's `as_text()` estimate.
pub fn estimate_with_arguments(messages: &[Message]) -> u32 {
    messages
        .iter()
        .map(|m| {
            estimate_text_tokens(&m.content.as_text())
                + m.tool_calls
                    .iter()
                    .map(|c| {
                        estimate_text_tokens(&c.name)
                            + estimate_text_tokens(&c.arguments.to_string())
                    })
                    .sum::<u32>()
        })
        .sum()
}

/// An assistant message with empty text whose tool call carries a big `write_file`
/// argument of about `tokens` tokens, followed by its tool result.
pub fn write_file_call(id: &str, tokens: u32) -> Vec<Message> {
    let body: String = (0..tokens).map(|i| format!("l{i} ")).collect();
    let call = hone_proto::ToolCallRequest {
        id: id.to_owned(),
        name: "write_file".to_owned(),
        arguments: serde_json::json!({ "path": "out.rs", "content": body }),
    };
    vec![
        Message {
            role: hone_proto::Role::Assistant,
            content: hone_proto::Content::Text(String::new()),
            tool_calls: vec![call],
            tool_call_id: None,
        },
        Message {
            role: hone_proto::Role::Tool,
            content: hone_proto::Content::Text("ok".to_owned()),
            tool_calls: vec![],
            tool_call_id: Some(id.to_owned()),
        },
    ]
}

// ---- A tiny OpenAI-compatible server, counting like a real tokenizer ----------------------

/// How the fake server counts and answers.
pub struct ServerCfg {
    /// True prompt tokens = ceil(server count x factor).
    pub factor: f32,
    /// Share of the prompt reported as `cached_tokens` (a warm cache).
    pub cache_share: f32,
    /// Answer the first request with a call to this tool.
    pub tool_call_first: Option<&'static str>,
}

pub struct Server {
    pub base_url: String,
    /// Every request body received, parsed.
    pub bodies: Arc<Mutex<Vec<Value>>>,
}

/// The server's own count of a chat-completions request body: message texts, tool-call
/// names and argument strings, and every tool definition, with cl100k as the tokenizer.
pub fn server_count(body: &Value, include_system: bool) -> u32 {
    let mut n = 0u32;
    for m in body["messages"].as_array().cloned().unwrap_or_default() {
        if !include_system && m["role"] == "system" {
            continue;
        }
        n += estimate_text_tokens(m["content"].as_str().unwrap_or(""));
        for c in m["tool_calls"].as_array().cloned().unwrap_or_default() {
            n += estimate_text_tokens(c["function"]["name"].as_str().unwrap_or(""));
            n += estimate_text_tokens(c["function"]["arguments"].as_str().unwrap_or(""));
        }
    }
    if include_system {
        for t in body["tools"].as_array().cloned().unwrap_or_default() {
            n += estimate_text_tokens(&t.to_string());
        }
    }
    n
}

pub async fn start_server(cfg: ServerCfg) -> Server {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let bodies: Arc<Mutex<Vec<Value>>> = Arc::new(Mutex::new(vec![]));
    let seen = Arc::clone(&bodies);
    let cfg = Arc::new(cfg);
    tokio::spawn(async move {
        loop {
            let Ok((mut sock, _)) = listener.accept().await else {
                return;
            };
            let (seen, cfg) = (Arc::clone(&seen), Arc::clone(&cfg));
            tokio::spawn(async move {
                let mut buf = Vec::new();
                let mut chunk = [0u8; 65536];
                let (head_end, len) = loop {
                    let n = sock.read(&mut chunk).await.unwrap_or(0);
                    if n == 0 {
                        return;
                    }
                    buf.extend_from_slice(&chunk[..n]);
                    if let Some(p) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                        let head = String::from_utf8_lossy(&buf[..p]).to_lowercase();
                        let len = head
                            .lines()
                            .find_map(|l| l.strip_prefix("content-length:"))
                            .and_then(|v| v.trim().parse::<usize>().ok())
                            .unwrap_or(0);
                        break (p + 4, len);
                    }
                };
                while buf.len() < head_end + len {
                    let n = sock.read(&mut chunk).await.unwrap_or(0);
                    if n == 0 {
                        return;
                    }
                    buf.extend_from_slice(&chunk[..n]);
                }
                let body: Value = serde_json::from_slice(&buf[head_end..head_end + len]).unwrap();
                let index = {
                    let mut g = seen.lock().unwrap();
                    g.push(body.clone());
                    g.len() - 1
                };
                let prompt = (server_count(&body, true) as f32 * cfg.factor).ceil() as u64;
                let cached = (prompt as f32 * cfg.cache_share).floor() as u64;
                let mut sse = String::new();
                match cfg.tool_call_first {
                    Some(tool) if index == 0 => {
                        sse.push_str(&format!("data: {}\n\n", serde_json::json!({"choices":[{"index":0,"delta":{"tool_calls":[{"index":0,"id":"call_1","type":"function","function":{"name":tool,"arguments":"{}"}}]},"finish_reason":null}]})));
                        sse.push_str("data: {\"choices\":[{\"index\":0,\"delta\":{},\"finish_reason\":\"tool_calls\"}]}\n\n");
                    }
                    _ => {
                        sse.push_str("data: {\"choices\":[{\"index\":0,\"delta\":{\"content\":\"ok\"},\"finish_reason\":null}]}\n\n");
                        sse.push_str("data: {\"choices\":[{\"index\":0,\"delta\":{},\"finish_reason\":\"stop\"}]}\n\n");
                    }
                }
                sse.push_str(&format!("data: {}\n\n", serde_json::json!({"choices":[],"usage":{"prompt_tokens":prompt,"completion_tokens":5,"prompt_tokens_details":{"cached_tokens":cached}}})));
                sse.push_str("data: [DONE]\n\n");
                let head = format!(
                    "HTTP/1.1 200 OK\r\ncontent-type: text/event-stream\r\ncontent-length: {}\r\nconnection: close\r\n\r\n",
                    sse.len()
                );
                let _ = sock.write_all(head.as_bytes()).await;
                let _ = sock.write_all(sse.as_bytes()).await;
                let _ = sock.shutdown().await;
            });
        }
    });
    Server {
        base_url: format!("http://{addr}"),
        bodies,
    }
}

/// A probe tool with a long description (so the schemas are a big part of every request).
pub struct ProbeTool {
    pub description: String,
}

#[async_trait]
impl hone_tools::Tool for ProbeTool {
    fn name(&self) -> &str {
        "probe"
    }
    fn description(&self) -> &str {
        &self.description
    }
    fn schema(&self) -> Value {
        serde_json::json!({ "type": "object", "properties": {} })
    }
    async fn call(
        &self,
        _i: hone_tools::ToolInput,
        _c: &hone_tools::ToolContext,
    ) -> Result<hone_tools::ToolOutput, hone_tools::ToolError> {
        Ok(hone_tools::ToolOutput::new(serde_json::json!("probed")))
    }
    fn layer(&self) -> hone_proto::ToolLayer {
        hone_proto::ToolLayer::Native
    }
    fn is_read_only(&self) -> bool {
        true
    }
}

pub struct ServerRig {
    pub h: AgentHandle,
    pub server: Server,
}

pub const SERVER_MODEL: &str = "openai:custom-model";

/// An agent talking to the real `OpenAiProvider` (so usage goes through the adapter's
/// conversion) against the fake server. `tool_description_words` > 0 registers `probe`.
pub async fn server_rig(cfg: ServerCfg, tool_description_words: usize) -> ServerRig {
    let server = start_server(cfg).await;
    let provider = Arc::new(hone_providers::OpenAiProvider::with_base_url(
        "test-key",
        server.base_url.clone(),
    ));
    let mut c = agent_config(MODEL, Calib::constant(1.0));
    c.provider = provider;
    c.model = ModelId::new(SERVER_MODEL);
    c.pricing.model = ModelId::new(SERVER_MODEL);
    if tool_description_words > 0 {
        let description: String = (0..tool_description_words)
            .map(|i| format!("w{i} "))
            .collect();
        c.tools = ToolRegistry::builder()
            .register(Box::new(ProbeTool { description }))
            .build();
    }
    ServerRig {
        h: AgentHandle::spawn(c),
        server,
    }
}

impl ServerRig {
    pub async fn fill_to(&self, tag: &str, target: u32) {
        let have = estimate_with_arguments(&self.h.get_messages().await);
        if have < target {
            self.h.load_history(filler(tag, target - have)).await;
        }
    }
    pub async fn turn(&self, input: &str) -> Vec<Value> {
        let (tx, mut rx) = mpsc::channel::<AgentEvent>(4096);
        self.h.run_turn(input, tx).await.expect("turn");
        let mut out = vec![];
        while let Ok(e) = rx.try_recv() {
            if let AgentEvent::ContextAssembled { receipt } = e {
                out.push(serde_json::to_value(&receipt).unwrap());
            }
        }
        out
    }
    /// The server's count of the non-system messages of its n-th request.
    pub fn history_tokens_of_request(&self, n: usize) -> u32 {
        server_count(&self.server.bodies.lock().unwrap()[n], false)
    }
}

// ---- P0-C: a provider that calls tools, and tools that return big results ----------------

/// Round `i` (the i-th model call of the session) calls these tools; an empty round or a call
/// past the end answers with text. With `ratio`, every call reports `ratio x` Hone's estimate.
pub struct ToolScript {
    rounds: Vec<Vec<hone_proto::ToolCallRequest>>,
    ratio: Option<f32>,
    n: AtomicUsize,
    pub requests: Mutex<Vec<CompletionRequest>>,
}

impl ToolScript {
    pub fn new(rounds: Vec<Vec<hone_proto::ToolCallRequest>>, ratio: Option<f32>) -> Arc<Self> {
        Arc::new(Self {
            rounds,
            ratio,
            n: AtomicUsize::new(0),
            requests: Mutex::new(Vec::new()),
        })
    }
    pub fn request(&self, i: usize) -> CompletionRequest {
        self.requests.lock().unwrap()[i].clone()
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
impl ModelProvider for ToolScript {
    fn id(&self) -> &str {
        "toolscript"
    }
    fn display_name(&self) -> &str {
        "ToolScript"
    }
    fn supported_models(&self) -> Vec<ModelInfo> {
        vec![]
    }
    async fn complete(
        &self,
        r: CompletionRequest,
    ) -> Result<Pin<Box<dyn Stream<Item = ProviderEvent> + Send>>, ProviderError> {
        let i = self.n.fetch_add(1, Ordering::SeqCst);
        let est = estimate_with_arguments(&r.messages);
        self.requests.lock().unwrap().push(r);
        let calls = self.rounds.get(i).cloned().unwrap_or_default();
        let mut events: Vec<ProviderEvent> = vec![];
        if calls.is_empty() {
            events.push(ProviderEvent::Token { text: "ok".into() });
        }
        events.extend(calls.into_iter().map(ProviderEvent::ToolCall));
        if let Some(ratio) = self.ratio {
            events.push(ProviderEvent::Usage(TokenUsage {
                input: (est as f32 * ratio).ceil() as u32,
                output: 5,
                ..Default::default()
            }));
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
}

/// What a `BigTool` returns.
#[derive(Clone)]
pub enum Out {
    Value(Value),
    Error(String),
}

pub struct BigTool {
    pub name: &'static str,
    pub read_only: bool,
    pub mcp: bool,
    pub out: Out,
}

#[async_trait]
impl hone_tools::Tool for BigTool {
    fn name(&self) -> &str {
        self.name
    }
    fn description(&self) -> &str {
        "returns a fixed result"
    }
    fn schema(&self) -> Value {
        serde_json::json!({ "type": "object" })
    }
    async fn call(
        &self,
        _i: hone_tools::ToolInput,
        _c: &hone_tools::ToolContext,
    ) -> Result<hone_tools::ToolOutput, hone_tools::ToolError> {
        match &self.out {
            Out::Value(v) => Ok(hone_tools::ToolOutput::new(v.clone())),
            Out::Error(m) => Err(hone_tools::ToolError::Other(m.clone())),
        }
    }
    fn layer(&self) -> hone_proto::ToolLayer {
        if self.mcp {
            hone_proto::ToolLayer::Mcp
        } else {
            hone_proto::ToolLayer::Native
        }
    }
    fn is_read_only(&self) -> bool {
        self.read_only
    }
}

pub fn tool(name: &'static str, read_only: bool, out: Out) -> Box<dyn hone_tools::Tool> {
    Box::new(BigTool {
        name,
        read_only,
        mcp: false,
        out,
    })
}

pub fn tool_call(id: &str, name: &str) -> hone_proto::ToolCallRequest {
    hone_proto::ToolCallRequest {
        id: id.to_owned(),
        name: name.to_owned(),
        arguments: serde_json::json!({}),
    }
}

pub struct CapRig {
    pub h: AgentHandle,
    pub provider: Arc<ToolScript>,
}

pub fn cap_rig(provider: Arc<ToolScript>, tools: Vec<Box<dyn hone_tools::Tool>>) -> CapRig {
    cap_rig_with(provider, tools, None, None)
}

pub fn cap_rig_with(
    provider: Arc<ToolScript>,
    tools: Vec<Box<dyn hone_tools::Tool>>,
    policy: Option<hone_core::PolicyConfig>,
    strategies: Option<Arc<hone_core::strategy::ResolvedStrategies>>,
) -> CapRig {
    let mut c = agent_config(MODEL, Calib::constant(1.0));
    c.provider = provider.clone();
    let mut b = ToolRegistry::builder();
    for t in tools {
        b = b.register(t);
    }
    c.tools = b.build();
    c.policy = policy;
    CapRig {
        h: AgentHandle::spawn_with_strategies(c, strategies),
        provider,
    }
}

impl CapRig {
    pub async fn fill_to(&self, tag: &str, target: u32) {
        let have = estimate_with_arguments(&self.h.get_messages().await);
        if have < target {
            self.h.load_history(filler(tag, target - have)).await;
        }
    }
    pub async fn turn(&self, input: &str) -> Vec<Value> {
        let (tx, mut rx) = mpsc::channel::<AgentEvent>(4096);
        self.h.run_turn(input, tx).await.expect("turn");
        let mut out = vec![];
        while let Ok(e) = rx.try_recv() {
            if let AgentEvent::ContextAssembled { receipt } = e {
                out.push(serde_json::to_value(&receipt).unwrap());
            }
        }
        out
    }
    /// The content of the tool-result message answering `id`, in the last request.
    pub fn tool_message(&self, id: &str) -> String {
        self.provider
            .last_request()
            .messages
            .iter()
            .find(|m| m.tool_call_id.as_deref() == Some(id))
            .unwrap_or_else(|| panic!("no tool result for {id} in the last request"))
            .content
            .as_text()
            .to_string()
    }
}

/// Source lines of about `tokens` tokens in all: `row-000042 alpha beta gamma delta epsilon\n`.
/// Linear: each line is counted once (not the whole string again), minus its framing.
pub fn lines_of(tokens: u32) -> String {
    let mut out = String::new();
    let mut total = 0u32;
    let mut i = 0usize;
    while total < tokens {
        let line = format!("row-{i:06} alpha beta gamma delta epsilon\n");
        total += estimate_text_tokens(&line) - 4;
        out.push_str(&line);
        i += 1;
    }
    out
}

/// Multi-byte text without a single newline or space, about `tokens` tokens (linear).
pub fn multibyte_of(tokens: u32) -> String {
    let chunk = "é日本語🙂ñ界".repeat(100);
    let per = estimate_text_tokens(&chunk) - 4;
    let mut out = String::new();
    let mut total = 0u32;
    while total < tokens {
        out.push_str(&chunk);
        total += per;
    }
    out
}

pub fn tool_call_args(id: &str, name: &str, args: Value) -> hone_proto::ToolCallRequest {
    hone_proto::ToolCallRequest {
        id: id.to_owned(),
        name: name.to_owned(),
        arguments: args,
    }
}

pub const MARKER_TAIL: &str = " tokens from the middle of this tool result; it was larger than {P}% of the context budget. Ask for less: read_file with an offset and limit, grep for what you need, or filter command output with grep, head or tail.]";

/// A tool message as the model sees it, taken apart. `visible` is the text a model reads: the
/// content itself, or the string inside it when the content is a JSON string.
pub struct Cut {
    pub head: String,
    pub tail: String,
    pub n: u64,
    pub marker: String,
}

pub fn visible(content: &str) -> String {
    match serde_json::from_str::<Value>(content) {
        Ok(Value::String(s)) => s,
        _ => content.to_owned(),
    }
}

/// Split `text` at the cut marker `[hone: cut about {N}{MARKER_TAIL with P}`; `None` when absent.
pub fn split_at_marker(text: &str, p: &str) -> Option<Cut> {
    let start = text.find("[hone: cut about ")?;
    let after = &text[start + "[hone: cut about ".len()..];
    let digits: String = after.chars().take_while(|c| c.is_ascii_digit()).collect();
    let n: u64 = digits.parse().ok()?;
    let tail_text = MARKER_TAIL.replace("{P}", p);
    let marker = format!("[hone: cut about {digits}{tail_text}");
    assert!(
        text[start..].starts_with(&marker),
        "marker text is not exactly as specified: {:?}",
        text[start..]
            .chars()
            .take(marker.chars().count() + 20)
            .collect::<String>()
    );
    Some(Cut {
        head: text[..start].trim_end_matches('\n').to_owned(),
        tail: text[start + marker.len()..]
            .trim_start_matches('\n')
            .to_owned(),
        n,
        marker,
    })
}
