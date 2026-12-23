//! A6 review: a failed request never shows credentials embedded in the base URL.

#![allow(clippy::expect_used, clippy::unwrap_used, clippy::panic)]

use hone_proto::{Message, ModelId};
use hone_providers::traits::CompletionRequest;
use hone_providers::{AnthropicProvider, ModelProvider, OllamaProvider, OpenAiProvider};

fn closed_port() -> u16 {
    let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    l.local_addr().unwrap().port()
}

fn request(model: &str) -> CompletionRequest {
    CompletionRequest {
        model: ModelId::new(model),
        messages: vec![Message::user("hi")],
        tools: Vec::new(),
        temperature: None,
        max_tokens: None,
        stop: Vec::new(),
        cancel: None,
        tool_results: None,
    }
}

/// The text of the error `complete` returns (Display and Debug both).
async fn error_text(p: &dyn ModelProvider, model: &str) -> String {
    match p.complete(request(model)).await {
        Ok(_) => panic!("expected a connection error"),
        Err(e) => format!("{e} | {e:?}"),
    }
}

fn assert_no_credentials(text: &str) {
    assert!(!text.contains("s3cret"), "{text}");
    assert!(!text.contains("user:"), "{text}");
}

#[tokio::test]
async fn ollama_connection_error_hides_url_credentials() {
    let port = closed_port();
    let p = OllamaProvider::new(format!("http://user:s3cret@127.0.0.1:{port}"));
    assert_no_credentials(&error_text(&p, "ollama:m").await);
}

#[tokio::test]
async fn openai_connection_error_hides_url_credentials() {
    let port = closed_port();
    let p = OpenAiProvider::with_base_url("sk-k", format!("http://user:s3cret@127.0.0.1:{port}"));
    assert_no_credentials(&error_text(&p, "openai:m").await);
}

#[tokio::test]
async fn anthropic_connection_error_hides_url_credentials() {
    let port = closed_port();
    let p =
        AnthropicProvider::with_base_url("sk-k", format!("http://user:s3cret@127.0.0.1:{port}"));
    assert_no_credentials(&error_text(&p, "anthropic:m").await);
}

#[tokio::test]
async fn connection_error_without_credentials_keeps_the_host_and_port() {
    let port = closed_port();
    let host = format!("127.0.0.1:{port}");
    let o = OllamaProvider::new(format!("http://{host}"));
    let a = OpenAiProvider::with_base_url("sk-k", format!("http://{host}"));
    let n = AnthropicProvider::with_base_url("sk-k", format!("http://{host}"));
    for text in [
        error_text(&o, "ollama:m").await,
        error_text(&a, "openai:m").await,
        error_text(&n, "anthropic:m").await,
    ] {
        assert!(text.contains(&host), "host dropped from: {text}");
    }
}
