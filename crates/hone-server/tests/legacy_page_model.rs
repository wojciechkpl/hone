//! A6 review: the legacy page at `/` sends no model unless the user picks one.

#![allow(clippy::expect_used, clippy::unwrap_used, clippy::panic)]

use axum::body::{Body, to_bytes};
use axum::http::{Request, StatusCode};
use hone_server::{AppState, router};
use tower::ServiceExt;

async fn page() -> String {
    let resp = router(AppState::new(None))
        .oneshot(Request::builder().uri("/").body(Body::empty()).unwrap())
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    let bytes = to_bytes(resp.into_body(), 4 * 1024 * 1024).await.unwrap();
    String::from_utf8(bytes.to_vec()).unwrap()
}

fn model_select(html: &str) -> &str {
    let start = html.find("<select id=\"model\"").expect("#model select");
    let end = html[start..].find("</select>").expect("select end") + start;
    &html[start..end]
}

#[tokio::test]
async fn first_option_of_model_select_is_the_empty_server_default() {
    let html = page().await;
    let select = model_select(&html);
    let first = select.split("<option").nth(1).expect("an option");
    assert!(first.contains("value=\"\""), "{first}");
    assert!(first.contains(">server default<"), "{first}");
}

#[tokio::test]
async fn server_default_is_the_selected_option() {
    let html = page().await;
    let select = model_select(&html);
    let options: Vec<&str> = select.split("<option").skip(1).collect();
    let selected: Vec<&&str> = options.iter().filter(|o| o.contains("selected")).collect();
    // Either the first option says `selected`, or no option does (a select shows its first).
    assert!(selected.len() <= 1, "{select}");
    if let Some(o) = selected.first() {
        assert!(o.contains("value=\"\""), "{select}");
    }
    assert!(options[0].contains("value=\"\""), "{select}");
}

#[tokio::test]
async fn request_body_sends_model_only_when_non_empty() {
    let html = page().await;
    assert!(
        !html.contains("model: modelEl.value,"),
        "an empty selection would be sent as model: \"\""
    );
    let compact: String = html.split_whitespace().collect();
    assert!(
        compact.contains("model:modelEl.value||undefined"),
        "the body must drop an empty model"
    );
}
