//! Static asset serving for the SolidJS web UI.
//!
//! The contents of `apps/webui/dist/` are embedded into the binary via
//! `rust-embed`, in debug builds too (its `debug-embed` feature), so
//! rebuild honed after `make webui` to serve a new build. Without a
//! built web UI the routes answer 404; it's not required for honed to
//! start.
//!
//! Routes:
//! - `GET /ui` and `GET /ui/` → serve `index.html`
//! - `GET /ui/<path>` → serve a hashed asset, with the SPA fallback
//!   (any path that doesn't match an asset returns `index.html` so
//!   client-side routing works on first navigation)

use axum::body::Body;
use axum::extract::Path;
use axum::http::{HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use rust_embed::Embed;

#[derive(Embed)]
#[folder = "../../apps/webui/dist/"]
struct WebUiAssets;

const INDEX: &str = "index.html";

/// `GET /ui` — serve the SPA shell. Equivalent to a `/ui/` request.
pub async fn serve_index() -> Response {
    serve_asset_or_index(INDEX)
}

/// `GET /ui/{*path}` — serve a hashed asset. If the path doesn't match
/// any embedded file, fall through to `index.html` so the SPA can route
/// client-side. The same fallback handles refresh-on-deep-link.
pub async fn serve_asset(Path(path): Path<String>) -> Response {
    let normalised = normalize_request_path(&path);
    serve_asset_or_index(&normalised)
}

fn serve_asset_or_index(path: &str) -> Response {
    if let Some(file) = WebUiAssets::get(path) {
        return embedded_file_response(path, file.data.as_ref());
    }
    // SPA fallback: index.html.
    if let Some(file) = WebUiAssets::get(INDEX) {
        return embedded_file_response(INDEX, file.data.as_ref());
    }
    // Web UI was not built into this binary. The desktop app + TUI
    // still work; this just means the browser surface is unavailable.
    (
        StatusCode::NOT_FOUND,
        "web UI is not bundled into this honed binary. Run `make webui` and rebuild.",
    )
        .into_response()
}

/// CSP for `/ui`: `'wasm-unsafe-eval'` because Shiki's Oniguruma engine compiles WebAssembly, `style-src-attr 'unsafe-inline'` because Shiki's HTML sets `style` attributes (`<style>` elements stay blocked).
pub(crate) const WEBUI_CSP: &str = "default-src 'self'; script-src 'self' 'wasm-unsafe-eval'; style-src 'self'; style-src-attr 'unsafe-inline'; img-src 'self'; font-src 'self'; connect-src 'self'; worker-src 'self'; manifest-src 'self'; object-src 'none'; base-uri 'self'; form-action 'self'; frame-ancestors 'none'";

fn embedded_file_response(path: &str, body: &[u8]) -> Response {
    let mime = mime_guess::from_path(path).first_or_octet_stream();
    let cache_control = if path.starts_with("assets/") {
        // Hashed asset: long cache.
        "public, max-age=31536000, immutable"
    } else {
        // index.html and the favicon: short cache so deploys are seen.
        "public, max-age=60"
    };
    Response::builder()
        .status(StatusCode::OK)
        .header(header::CONTENT_TYPE, mime.essence_str())
        .header(
            header::CACHE_CONTROL,
            HeaderValue::from_static(cache_control),
        )
        .header(
            header::CONTENT_SECURITY_POLICY,
            HeaderValue::from_static(WEBUI_CSP),
        )
        .header(
            header::X_CONTENT_TYPE_OPTIONS,
            HeaderValue::from_static("nosniff"),
        )
        .body(Body::from(body.to_vec()))
        // Never serve the file without the security headers.
        .unwrap_or_else(|_| StatusCode::INTERNAL_SERVER_ERROR.into_response())
}

/// Strip a leading `/`, reject `..`, and treat empty-string as `index.html`.
fn normalize_request_path(p: &str) -> String {
    let trimmed = p.trim_start_matches('/');
    if trimmed.is_empty() || trimmed.contains("..") {
        return INDEX.to_owned();
    }
    trimmed.to_owned()
}

#[cfg(test)]
#[allow(clippy::expect_used, clippy::unwrap_used, clippy::panic)]
mod tests {
    use super::*;

    #[test]
    fn normalize_strips_leading_slash() {
        assert_eq!(normalize_request_path("/assets/x.js"), "assets/x.js");
        assert_eq!(normalize_request_path("assets/x.js"), "assets/x.js");
    }

    #[test]
    fn normalize_falls_back_to_index_for_empty_or_traversal() {
        assert_eq!(normalize_request_path(""), INDEX);
        assert_eq!(normalize_request_path("/"), INDEX);
        assert_eq!(normalize_request_path("/../etc/passwd"), INDEX);
        assert_eq!(normalize_request_path("a/../b"), INDEX);
    }

    #[tokio::test]
    async fn serve_index_returns_200_or_404_depending_on_bundle() {
        let resp = serve_index().await;
        assert!(
            resp.status() == StatusCode::OK || resp.status() == StatusCode::NOT_FOUND,
            "unexpected status: {}",
            resp.status()
        );
    }

    // ---- A0: Content-Security-Policy + nosniff on every served file ----

    const EXPECTED_CSP: &str = "default-src 'self'; script-src 'self' 'wasm-unsafe-eval'; style-src 'self'; style-src-attr 'unsafe-inline'; img-src 'self'; font-src 'self'; connect-src 'self'; worker-src 'self'; manifest-src 'self'; object-src 'none'; base-uri 'self'; form-action 'self'; frame-ancestors 'none'";

    fn header_str<'a>(resp: &'a Response, name: &str) -> &'a str {
        resp.headers()
            .get(name)
            .unwrap_or_else(|| panic!("missing header {name}"))
            .to_str()
            .unwrap()
    }

    #[test]
    fn webui_csp_has_the_exact_spec_value() {
        assert_eq!(WEBUI_CSP, EXPECTED_CSP);
    }

    #[test]
    fn webui_csp_contains_required_directives() {
        for needle in [
            "script-src 'self' 'wasm-unsafe-eval'",
            "frame-ancestors 'none'",
            "connect-src 'self'",
            "object-src 'none'",
        ] {
            assert!(
                WEBUI_CSP.contains(needle),
                "CSP lacks `{needle}`: {WEBUI_CSP}"
            );
        }
    }

    #[test]
    fn webui_csp_forbids_unsafe_eval_and_inline_scripts() {
        // The quoted token `'unsafe-eval'` must not appear anywhere
        // (`'wasm-unsafe-eval'` is a different token and is allowed).
        assert!(
            !WEBUI_CSP
                .split_whitespace()
                .any(|t| t.trim_end_matches(';') == "'unsafe-eval'")
        );
        let script_src = WEBUI_CSP
            .split(';')
            .map(str::trim)
            .find(|d| d.starts_with("script-src"))
            .expect("script-src directive");
        assert!(!script_src.contains("'unsafe-inline'"), "{script_src}");
        assert!(!script_src.contains("'unsafe-eval'"), "{script_src}");
    }

    #[test]
    fn embedded_file_response_sets_csp_and_nosniff_on_index() {
        let resp = embedded_file_response("index.html", b"<html></html>");
        assert_eq!(resp.status(), StatusCode::OK);
        assert_eq!(header_str(&resp, "content-security-policy"), WEBUI_CSP);
        assert_eq!(header_str(&resp, "x-content-type-options"), "nosniff");
    }

    #[test]
    fn embedded_file_response_sets_csp_and_nosniff_on_hashed_asset() {
        let resp = embedded_file_response("assets/index-abc123.js", b"console.log(1)");
        assert_eq!(resp.status(), StatusCode::OK);
        assert_eq!(header_str(&resp, "content-security-policy"), WEBUI_CSP);
        assert_eq!(header_str(&resp, "x-content-type-options"), "nosniff");
    }

    #[test]
    fn embedded_file_response_keeps_cache_control_alongside_security_headers() {
        let asset = embedded_file_response("assets/a.js", b"x");
        assert_eq!(
            header_str(&asset, "cache-control"),
            "public, max-age=31536000, immutable"
        );
        let index = embedded_file_response("index.html", b"x");
        assert_eq!(header_str(&index, "cache-control"), "public, max-age=60");
    }
}
