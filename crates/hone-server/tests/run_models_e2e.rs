//! A6 (docs/plans/honed-models-spec.md): `/run` and `/orchestrate` run the model the user
//! config names, through the provider the config describes.

#![allow(clippy::expect_used, clippy::unwrap_used, clippy::panic)]

use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::body::{Body, to_bytes};
use axum::http::{Request, StatusCode};
use hone_config::resolve::ConfigLayer;
use hone_server::{AppState, ServerModels, router};
use serde_json::{Value, json};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;
use tower::ServiceExt;

/// A stub of Ollama's `POST /api/chat`: records each request body and streams NDJSON.
async fn stub_ollama(reply: &'static str) -> (String, Arc<Mutex<Vec<Value>>>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let seen: Arc<Mutex<Vec<Value>>> = Arc::default();
    let seen2 = Arc::clone(&seen);
    tokio::spawn(async move {
        loop {
            let Ok((mut sock, _)) = listener.accept().await else {
                return;
            };
            let seen = Arc::clone(&seen2);
            tokio::spawn(async move {
                let mut buf = Vec::new();
                let mut chunk = [0u8; 4096];
                let (head_end, content_len) = loop {
                    let n = sock.read(&mut chunk).await.unwrap_or(0);
                    if n == 0 {
                        return;
                    }
                    buf.extend_from_slice(&chunk[..n]);
                    if let Some(i) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                        let head = String::from_utf8_lossy(&buf[..i]).to_lowercase();
                        let len = head
                            .lines()
                            .find_map(|l| l.strip_prefix("content-length:"))
                            .and_then(|v| v.trim().parse::<usize>().ok())
                            .unwrap_or(0);
                        break (i + 4, len);
                    }
                };
                while buf.len() < head_end + content_len {
                    let n = sock.read(&mut chunk).await.unwrap_or(0);
                    if n == 0 {
                        break;
                    }
                    buf.extend_from_slice(&chunk[..n]);
                }
                let head = String::from_utf8_lossy(&buf[..head_end]).to_string();
                if head.starts_with("POST /api/chat") {
                    if let Ok(v) = serde_json::from_slice::<Value>(&buf[head_end..]) {
                        seen.lock().unwrap().push(v);
                    }
                }
                let body = format!(
                    "{}\n{}\n",
                    json!({"message": {"role": "assistant", "content": reply}, "done": false}),
                    json!({"done": true, "prompt_eval_count": 3, "eval_count": 2}),
                );
                let resp = format!(
                    "HTTP/1.1 200 OK\r\ncontent-type: application/x-ndjson\r\nconnection: close\r\n\r\n{body}"
                );
                let _ = sock.write_all(resp.as_bytes()).await;
                let _ = sock.shutdown().await;
            });
        }
    });
    (format!("http://{addr}"), seen)
}

fn models(toml: &str) -> ServerModels {
    let l = ConfigLayer::from_toml("/test/config.toml", toml).expect("parse");
    ServerModels::from_user_config(Some(&l), &|_| None).expect("models")
}

fn state_with(models: ServerModels) -> AppState {
    let tmp = tempfile::tempdir().unwrap();
    let root = std::fs::canonicalize(tmp.path()).unwrap();
    // Leak the directory for the test's lifetime; the state only needs the path.
    std::mem::forget(tmp);
    AppState::new(None)
        .with_provider_key(None)
        .with_workspace_root(root)
        .with_models(models)
}

fn post(uri: &str, body: Value) -> Request<Body> {
    Request::builder()
        .method("POST")
        .uri(uri)
        .header("content-type", "application/json")
        .body(Body::from(body.to_string()))
        .unwrap()
}

async fn body_text(resp: axum::response::Response) -> String {
    let bytes = tokio::time::timeout(
        Duration::from_secs(20),
        to_bytes(resp.into_body(), 16 * 1024 * 1024),
    )
    .await
    .expect("stream did not finish")
    .unwrap();
    String::from_utf8(bytes.to_vec()).unwrap()
}

fn event_names(body: &str) -> Vec<String> {
    body.lines()
        .filter_map(|l| l.strip_prefix("event: "))
        .map(str::to_owned)
        .collect()
}

#[tokio::test]
async fn run_with_no_model_uses_the_configured_ollama_model_end_to_end() {
    let (url, seen) = stub_ollama("hello from the stub").await;
    let cfg = format!(
        "default_model = \"ollama:stub-model\"\n[providers.ollama]\nbase_url = \"{url}\"\n"
    );
    let app = router(state_with(models(&cfg)));

    let resp = app
        .oneshot(post("/run", json!({ "prompt": "hi" })))
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    let body = body_text(resp).await;

    let reqs = seen.lock().unwrap().clone();
    assert!(!reqs.is_empty(), "the stub saw no request; SSE: {body}");
    assert_eq!(reqs[0]["model"], "stub-model", "{:?}", reqs[0]);
    assert!(body.contains("hello from the stub"), "{body}");
    assert!(
        !event_names(&body).contains(&"error".to_owned()),
        "unexpected error event: {body}"
    );
}

#[tokio::test]
async fn run_with_an_explicit_ollama_model_overrides_the_default() {
    let (url, seen) = stub_ollama("explicit").await;
    let cfg = format!("[providers.ollama]\nbase_url = \"{url}\"\n");
    let app = router(state_with(models(&cfg)));

    let resp = app
        .oneshot(post(
            "/run",
            json!({ "prompt": "hi", "model": "ollama:other-model:7b" }),
        ))
        .await
        .unwrap();
    let body = body_text(resp).await;
    let reqs = seen.lock().unwrap().clone();
    assert_eq!(reqs[0]["model"], "other-model:7b", "{body}");
    assert!(!event_names(&body).contains(&"error".to_owned()), "{body}");
}

#[tokio::test]
async fn run_with_openai_model_and_no_key_sends_one_error_naming_the_variable() {
    let app = router(state_with(
        ServerModels::from_user_config(None, &|_| None).unwrap(),
    ));
    let resp = app
        .oneshot(post(
            "/run",
            json!({ "prompt": "hi", "model": "openai:gpt-x" }),
        ))
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    let body = body_text(resp).await;
    let names = event_names(&body);
    assert_eq!(names.iter().filter(|n| *n == "error").count(), 1, "{body}");
    assert!(
        body.contains("OPENAI_API_KEY is not configured on this server."),
        "{body}"
    );
}

#[tokio::test]
async fn run_with_anthropic_model_and_no_key_keeps_the_old_message() {
    let app = router(state_with(
        ServerModels::from_user_config(None, &|_| None).unwrap(),
    ));
    let resp = app
        .oneshot(post("/run", json!({ "prompt": "hi" })))
        .await
        .unwrap();
    let body = body_text(resp).await;
    assert!(
        body.contains("ANTHROPIC_API_KEY is not configured on this server."),
        "{body}"
    );
}

#[tokio::test]
async fn run_with_claude_cli_model_is_a_400_before_any_stream() {
    let app = router(state_with(
        ServerModels::from_user_config(None, &|_| None).unwrap(),
    ));
    let resp = app
        .oneshot(post(
            "/run",
            json!({ "prompt": "hi", "model": "claude-cli:sonnet" }),
        ))
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::BAD_REQUEST);
}

#[tokio::test]
async fn orchestrate_with_claude_cli_model_is_a_400() {
    for uri in ["/orchestrate", "/orchestrate?dry_run=true"] {
        let app = router(state_with(
            ServerModels::from_user_config(None, &|_| None).unwrap(),
        ));
        let resp = app
            .oneshot(post(
                uri,
                json!({ "prompt": "hi", "model": "claude-cli:sonnet" }),
            ))
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::BAD_REQUEST, "{uri}");
    }
}

#[tokio::test]
async fn orchestrate_with_openai_model_and_no_key_sends_the_error_event() {
    let app = router(state_with(
        ServerModels::from_user_config(None, &|_| None).unwrap(),
    ));
    let resp = app
        .oneshot(post(
            "/orchestrate",
            json!({ "prompt": "hi", "model": "openai:gpt-x" }),
        ))
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    let body = body_text(resp).await;
    assert!(
        body.contains("OPENAI_API_KEY is not configured on this server."),
        "{body}"
    );
}

// ---- A6 review: OpenAI end to end, unreachable Ollama ----

/// A stub of `POST /v1/chat/completions`: records (request head, JSON body) and streams SSE.
async fn stub_openai(reply: &'static str) -> (String, Arc<Mutex<Vec<(String, Value)>>>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let seen: Arc<Mutex<Vec<(String, Value)>>> = Arc::default();
    let seen2 = Arc::clone(&seen);
    tokio::spawn(async move {
        loop {
            let Ok((mut sock, _)) = listener.accept().await else {
                return;
            };
            let seen = Arc::clone(&seen2);
            tokio::spawn(async move {
                let mut buf = Vec::new();
                let mut chunk = [0u8; 4096];
                let (head_end, content_len) = loop {
                    let n = sock.read(&mut chunk).await.unwrap_or(0);
                    if n == 0 {
                        return;
                    }
                    buf.extend_from_slice(&chunk[..n]);
                    if let Some(i) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                        let head = String::from_utf8_lossy(&buf[..i]).to_lowercase();
                        let len = head
                            .lines()
                            .find_map(|l| l.strip_prefix("content-length:"))
                            .and_then(|v| v.trim().parse::<usize>().ok())
                            .unwrap_or(0);
                        break (i + 4, len);
                    }
                };
                while buf.len() < head_end + content_len {
                    let n = sock.read(&mut chunk).await.unwrap_or(0);
                    if n == 0 {
                        break;
                    }
                    buf.extend_from_slice(&chunk[..n]);
                }
                let head = String::from_utf8_lossy(&buf[..head_end]).to_string();
                if head.starts_with("POST /v1/chat/completions") {
                    if let Ok(v) = serde_json::from_slice::<Value>(&buf[head_end..]) {
                        seen.lock().unwrap().push((head, v));
                    }
                }
                let body = format!(
                    "data: {}\n\ndata: {}\n\ndata: [DONE]\n\n",
                    json!({"choices": [{"index": 0, "delta": {"role": "assistant", "content": reply}, "finish_reason": null}]}),
                    json!({"choices": [{"index": 0, "delta": {}, "finish_reason": "stop"}], "usage": {"prompt_tokens": 3, "completion_tokens": 2}}),
                );
                let resp = format!(
                    "HTTP/1.1 200 OK\r\ncontent-type: text/event-stream\r\nconnection: close\r\n\r\n{body}"
                );
                let _ = sock.write_all(resp.as_bytes()).await;
                let _ = sock.shutdown().await;
            });
        }
    });
    (format!("http://{addr}"), seen)
}

#[tokio::test]
async fn run_with_the_configured_openai_model_reaches_the_stub_with_the_key() {
    let (url, seen) = stub_openai("hello from the openai stub").await;
    let cfg =
        format!("default_model = \"openai:stub-gpt\"\n[providers.openai]\nbase_url = \"{url}\"\n");
    let l = ConfigLayer::from_toml("/test/config.toml", &cfg).expect("parse");
    let m = ServerModels::from_user_config(Some(&l), &|k| {
        (k == "OPENAI_API_KEY").then(|| "sk-stub-key".to_owned())
    })
    .expect("models");
    let app = router(state_with(m));

    let resp = app
        .oneshot(post("/run", json!({ "prompt": "hi" })))
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    let body = body_text(resp).await;

    let reqs = seen.lock().unwrap().clone();
    assert!(!reqs.is_empty(), "the stub saw no request; SSE: {body}");
    let (head, json_body) = &reqs[0];
    assert!(
        head.to_lowercase()
            .contains("authorization: bearer sk-stub-key"),
        "{head}"
    );
    assert_eq!(json_body["model"], "stub-gpt", "{json_body}");
    assert!(body.contains("hello from the openai stub"), "{body}");
    assert!(
        !event_names(&body).contains(&"error".to_owned()),
        "unexpected error event: {body}"
    );
    assert!(event_names(&body).contains(&"done".to_owned()), "{body}");
}

#[tokio::test]
async fn run_with_unreachable_ollama_sends_exactly_one_error_event_and_ends() {
    // A port that was free a moment ago and has nothing listening.
    let port = {
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        l.local_addr().unwrap().port()
    };
    let cfg = format!(
        "default_model = \"ollama:gone\"\n[providers.ollama]\nbase_url = \"http://127.0.0.1:{port}\"\n"
    );
    let app = router(state_with(models(&cfg)));
    let outcome = tokio::time::timeout(Duration::from_secs(20), async {
        let resp = app
            .oneshot(post("/run", json!({ "prompt": "hi" })))
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
        body_text(resp).await
    })
    .await
    .expect("the run hung instead of ending with an error");
    let errors = event_names(&outcome)
        .into_iter()
        .filter(|n| n == "error")
        .count();
    assert_eq!(errors, 1, "{outcome}");
}
