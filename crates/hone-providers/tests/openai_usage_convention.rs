#![allow(clippy::expect_used, clippy::unwrap_used, clippy::panic)]
//! B7 of `docs/plans/harness-p0-2026-12.md` (P0-B): `TokenUsage.input` excludes cached prompt
//! tokens, as Anthropic's does and as `PricingEntry::calculate_cost` assumes. The OpenAI
//! adapter reports `input = prompt_tokens - cached_tokens` and `cache_read = cached_tokens`;
//! without `prompt_tokens_details`, `input = prompt_tokens`.

use futures::StreamExt;
use hone_proto::{Message, ModelId, PricingEntry, ProviderEvent, TokenUsage};
use hone_providers::{CompletionRequest, ModelProvider, OpenAiProvider};
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

async fn usage_for(usage_json: &str, inline: bool) -> TokenUsage {
    let server = MockServer::start().await;
    let text = r#"{"choices":[{"index":0,"delta":{"content":"hi"},"finish_reason":null}]}"#;
    let body = if inline {
        format!(
            "data: {text}\n\ndata: {{\"choices\":[{{\"index\":0,\"delta\":{{}},\"finish_reason\":\"stop\"}}],\"usage\":{usage_json}}}\n\ndata: [DONE]\n\n"
        )
    } else {
        format!(
            "data: {text}\n\ndata: {{\"choices\":[{{\"index\":0,\"delta\":{{}},\"finish_reason\":\"stop\"}}]}}\n\ndata: {{\"choices\":[],\"usage\":{usage_json}}}\n\ndata: [DONE]\n\n"
        )
    };
    Mock::given(method("POST"))
        .and(path("/v1/chat/completions"))
        .respond_with(
            ResponseTemplate::new(200)
                .insert_header("content-type", "text/event-stream")
                .set_body_string(body),
        )
        .mount(&server)
        .await;
    let provider = OpenAiProvider::with_base_url("test-key", server.uri());
    let req = CompletionRequest::new(ModelId::new("openai:gpt-4o"), vec![Message::user("hi")]);
    let events: Vec<ProviderEvent> = provider.complete(req).await.unwrap().collect().await;
    let all: Vec<TokenUsage> = events
        .iter()
        .filter_map(|e| match e {
            ProviderEvent::Usage(u) => Some(*u),
            _ => None,
        })
        .collect();
    assert_eq!(all.len(), 1, "{events:?}");
    all[0]
}

const WARM: &str = r#"{"prompt_tokens":1500,"completion_tokens":3,"prompt_tokens_details":{"cached_tokens":1024}}"#;

#[tokio::test]
async fn test_b7_cached_tokens_should_be_taken_out_of_input_in_a_trailing_usage_chunk() {
    let u = usage_for(WARM, false).await;

    assert_eq!((u.input, u.cache_read, u.output), (476, 1024, 3));
    assert_eq!(u.input + u.cache_read, 1500, "the prompt is counted once");
}

#[tokio::test]
async fn test_b7_cached_tokens_should_be_taken_out_of_input_in_the_finish_chunk() {
    let u = usage_for(WARM, true).await;

    assert_eq!((u.input, u.cache_read, u.output), (476, 1024, 3));
}

#[tokio::test]
async fn test_b7_edge_cases_should_follow_the_same_convention() {
    // Everything cached: nothing is left as input.
    let u = usage_for(
        r#"{"prompt_tokens":2048,"completion_tokens":1,"prompt_tokens_details":{"cached_tokens":2048}}"#,
        false,
    )
    .await;
    assert_eq!((u.input, u.cache_read), (0, 2048));
    // No prompt_tokens_details, or zero cached tokens: input is the whole prompt.
    let u = usage_for(r#"{"prompt_tokens":11,"completion_tokens":7}"#, false).await;
    assert_eq!((u.input, u.cache_read, u.output), (11, 0, 7));
    let u = usage_for(
        r#"{"prompt_tokens":900,"completion_tokens":1,"prompt_tokens_details":{"cached_tokens":0}}"#,
        false,
    )
    .await;
    assert_eq!((u.input, u.cache_read), (900, 0));
}

#[tokio::test]
async fn test_b7_an_openai_usage_should_cost_the_uncached_part_at_the_input_rate_and_the_cached_part_at_the_cache_rate()
 {
    let u = usage_for(WARM, false).await;
    let pricing = PricingEntry {
        model: ModelId::new("openai:gpt-4o"),
        input_per_million: 2.5,
        output_per_million: 10.0,
        cache_read_per_million: Some(1.25),
        cache_creation_per_million: None,
        long_prompt: None,
    };

    let cost = pricing.calculate_cost(u.input, u.output, u.cache_read, u.cache_creation);

    let want = 476.0 * 2.5e-6 + 1024.0 * 1.25e-6 + 3.0 * 10.0e-6;
    assert!((cost - want).abs() < 1e-12, "cost {cost}, want {want}");
}
