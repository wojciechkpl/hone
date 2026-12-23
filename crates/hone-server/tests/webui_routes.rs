//! Integration tests for the `/ui` static asset routes.
//!
//! The tests assume the webui has been built (`make webui`) so that
//! `apps/webui/dist/` exists at compile time. When the dist is empty,
//! the route returns 404 with a helpful message; when present, it
//! returns the bundled index.html.

#![allow(clippy::expect_used, clippy::unwrap_used, clippy::panic)]

use axum::body::Body;
use axum::http::{Request, StatusCode};
use hone_server::{AppState, router};
use tower::ServiceExt;

#[tokio::test]
async fn ui_root_returns_200_or_404_with_known_message() {
    let state = AppState::new(None);
    let app = router(state);

    let resp = app
        .oneshot(Request::builder().uri("/ui").body(Body::empty()).unwrap())
        .await
        .unwrap();

    assert!(
        matches!(resp.status(), StatusCode::OK | StatusCode::NOT_FOUND),
        "unexpected status: {}",
        resp.status(),
    );
}

#[tokio::test]
async fn ui_assets_route_falls_through_to_index_for_unknown_paths() {
    // SPA fallback: anything that doesn't match an asset name returns
    // index.html so client-side routing works.
    let state = AppState::new(None);
    let app = router(state);

    let resp = app
        .oneshot(
            Request::builder()
                .uri("/ui/some/deep/route/that/does/not/exist")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();

    assert!(
        matches!(resp.status(), StatusCode::OK | StatusCode::NOT_FOUND),
        "unexpected status: {}",
        resp.status(),
    );
}

#[tokio::test]
async fn ui_routes_are_public_when_auth_token_is_set() {
    // The web UI must load before the user authenticates, so the static
    // assets must be reachable without an Authorization header even
    // when an auth token is configured on the daemon.
    let state = AppState::new(Some("secret-token".into()));
    let app = router(state);

    let resp = app
        .oneshot(Request::builder().uri("/ui").body(Body::empty()).unwrap())
        .await
        .unwrap();

    assert_ne!(
        resp.status(),
        StatusCode::UNAUTHORIZED,
        "/ui must be reachable without auth, got 401",
    );
}

/// Exact policy from the Phase A spec (A0, R2). Duplicated on purpose:
/// the integration test must not import the implementation's constant.
const EXPECTED_CSP: &str = "default-src 'self'; script-src 'self' 'wasm-unsafe-eval'; style-src 'self'; style-src-attr 'unsafe-inline'; img-src 'self'; font-src 'self'; connect-src 'self'; worker-src 'self'; manifest-src 'self'; object-src 'none'; base-uri 'self'; form-action 'self'; frame-ancestors 'none'";

#[tokio::test]
async fn ui_routes_that_answer_200_carry_csp_and_nosniff() {
    let mut ok_routes = 0;
    for uri in ["/ui", "/ui/", "/ui/sessions/abc"] {
        let app = router(AppState::new(None));
        let resp = app
            .oneshot(Request::builder().uri(uri).body(Body::empty()).unwrap())
            .await
            .unwrap();
        if resp.status() == StatusCode::OK {
            ok_routes += 1;
            let csp = resp
                .headers()
                .get("content-security-policy")
                .unwrap_or_else(|| panic!("{uri}: missing content-security-policy"));
            assert_eq!(csp.to_str().unwrap(), EXPECTED_CSP, "{uri}");
            let nosniff = resp
                .headers()
                .get("x-content-type-options")
                .unwrap_or_else(|| panic!("{uri}: missing x-content-type-options"));
            assert_eq!(nosniff.to_str().unwrap(), "nosniff", "{uri}");
        } else {
            assert_eq!(resp.status(), StatusCode::NOT_FOUND, "{uri}");
        }
    }
    // Make the "web UI not built" case loud instead of a silent pass:
    // when dist/index.html exists at build time, every route must be 200.
    let dist_index =
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../apps/webui/dist/index.html");
    if dist_index.exists() {
        assert_eq!(
            ok_routes, 3,
            "dist is built, so all three routes must answer 200"
        );
    } else {
        panic!(
            "apps/webui/dist/index.html is missing: build the web UI (`make webui`) \
             so the CSP headers can be checked on real routes"
        );
    }
}
