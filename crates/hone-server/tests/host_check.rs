//! docs/plans/honed-host-check-spec.md (H1-H7 and the API section): `honed` answers only to
//! host names it knows, so a DNS-rebinding page can't drive it.

#![allow(clippy::expect_used, clippy::unwrap_used, clippy::panic)]

use std::time::Duration;

use axum::body::{Body, to_bytes};
use axum::http::{Request, StatusCode};
use hone_server::{
    AppState, BoreTunnelManager, HONE_MAX_BODY_BYTES, HostAllowlist, RateLimiter, router,
};
use serde_json::Value;
use tower::ServiceExt;

const WARNING: &str = "honed: warning: HONE_ALLOWED_HOSTS=* turns off the Host check, which protects against DNS rebinding";

fn list(value: &str) -> HostAllowlist {
    HostAllowlist::parse(value).expect("valid HONE_ALLOWED_HOSTS")
}

fn bad_entry_message(entry: &str) -> String {
    format!(
        "HONE_ALLOWED_HOSTS entry \"{entry}\" isn't a host name; give only the name, \
         for example mac.tailnet.ts.net"
    )
}

// ---------------------------------------------------------------------------
// H1: always allowed
// ---------------------------------------------------------------------------

#[test]
fn h1_default_list_allows_localhost_and_its_subdomains() {
    let l = HostAllowlist::default();
    for h in [
        "localhost",
        "localhost:3117",
        "LOCALHOST:3117",
        "localhost.",
        "localhost.:3117",
        "app.localhost",
        "a.b.localhost:8080",
    ] {
        assert!(l.allows(h), "{h}");
    }
}

#[test]
fn h1_default_list_refuses_names_that_only_look_like_localhost() {
    let l = HostAllowlist::default();
    for h in [
        "notlocalhost",
        "evillocalhost",
        "localhost.evil.example",
        "localhost.evil.example:3117",
        "evil.example",
    ] {
        assert!(!l.allows(h), "{h}");
    }
}

#[test]
fn h1_default_list_allows_ip_literals() {
    let l = HostAllowlist::default();
    for h in [
        "127.0.0.1",
        "127.0.0.1:3117",
        "192.168.1.5",
        "100.64.0.7:3117",
        "[::1]",
        "[::1]:3117",
        "[fd7a:115c:a1e0::1]",
        "[fd7a:115c:a1e0::1]:443",
    ] {
        assert!(l.allows(h), "{h}");
    }
}

#[test]
fn h1_a_dotted_name_that_is_not_an_ipv4_literal_is_not_allowed() {
    let l = HostAllowlist::default();
    for h in ["999.1.1.1", "1.2.3.evil.example"] {
        assert!(!l.allows(h), "{h}");
    }
}

#[test]
fn h1_default_list_has_no_extra_names_and_does_not_allow_all() {
    let l = HostAllowlist::default();
    assert!(l.extra_names().is_empty());
    assert!(!l.allows_all());
}

// ---------------------------------------------------------------------------
// H2: HONE_ALLOWED_HOSTS
// ---------------------------------------------------------------------------

#[test]
fn h2_exact_name_matches_only_that_name_case_insensitively_with_any_port() {
    let l = list("mac.tailnet.ts.net");
    for h in [
        "mac.tailnet.ts.net",
        "mac.tailnet.ts.net:443",
        "MAC.Tailnet.TS.net",
        "mac.tailnet.ts.net.",
        "mac.tailnet.ts.net.:3117",
    ] {
        assert!(l.allows(h), "{h}");
    }
    for h in [
        "other.tailnet.ts.net",
        "xmac.tailnet.ts.net",
        "tailnet.ts.net",
        "mac.tailnet.ts.net.evil.example",
        "evil.example",
    ] {
        assert!(!l.allows(h), "{h}");
    }
}

#[test]
fn h2_entries_are_trimmed_and_empty_entries_ignored() {
    let l = list(" a.example , ,,b.example,  ");
    assert!(l.allows("a.example"));
    assert!(l.allows("b.example"));
    assert_eq!(l.extra_names(), vec!["a.example", "b.example"]);
}

#[test]
fn h2_empty_value_is_the_default_list() {
    for v in ["", "   ", ",,"] {
        let l = list(v);
        assert!(l.extra_names().is_empty(), "{v:?}");
        assert!(!l.allows("evil.example"), "{v:?}");
        assert!(l.allows("localhost"), "{v:?}");
    }
}

#[test]
fn h2_entry_with_trailing_dot_or_capitals_is_normalised() {
    let l = list("Mac.Example.");
    assert!(l.allows("mac.example"));
    assert_eq!(l.extra_names(), vec!["mac.example"]);
}

#[test]
fn h2_wildcard_matches_any_depth_but_not_the_bare_domain() {
    let l = list("*.example.com");
    for h in [
        "a.example.com",
        "a.b.example.com",
        "A.Example.COM:80",
        "a.example.com.",
    ] {
        assert!(l.allows(h), "{h}");
    }
    for h in [
        "example.com",
        "evilexample.com",
        "a.example.com.evil.org",
        "example.com.evil.org",
    ] {
        assert!(!l.allows(h), "{h}");
    }
}

#[test]
fn h2_star_alone_allows_every_host() {
    let l = list("*");
    assert!(l.allows_all());
    assert!(l.allows("evil.example"));
    assert!(l.allows("evil.example:3117"));
}

#[test]
fn h2_star_wins_even_with_other_entries() {
    let l = list("a.example, *, b.example");
    assert!(l.allows_all());
    assert!(l.allows("anything.example"));
}

#[test]
fn h2_ip_literal_entries_are_accepted_and_change_nothing() {
    let l = list("127.0.0.1, [::1], 10.0.0.9");
    assert!(!l.allows_all());
    assert!(!l.allows("evil.example"));
    assert!(l.allows("10.0.0.9:3117"));
}

#[test]
fn h2_invalid_entries_are_errors_naming_the_entry() {
    for entry in [
        "https://mac.tailnet.ts.net",
        "http://x.example",
        "mac.tailnet.ts.net:3117",
        "mac.tailnet.ts.net/path",
        "x.example/",
        "a*.example",
        "foo.*.example",
        "*foo.example",
        "*.*.example",
        "x.*",
        "*.a_b.example",
        "*.a b.example",
        "bad_name.example",
        "caf\u{e9}.example",
        "a..b",
        "*.a..b",
    ] {
        match HostAllowlist::parse(entry) {
            Ok(_) => panic!("{entry:?} should be refused"),
            Err(e) => assert!(
                e.to_string().contains(&bad_entry_message(entry)),
                "{entry:?}: {e}"
            ),
        }
    }
}

#[test]
fn h2_the_exact_error_text_is_the_spec_message() {
    let e = HostAllowlist::parse("https://mac.tailnet.ts.net").unwrap_err();
    assert!(
        e.to_string().contains(
            "HONE_ALLOWED_HOSTS entry \"https://mac.tailnet.ts.net\" isn't a host name; give only the name, for example mac.tailnet.ts.net"
        ),
        "{e}"
    );
}

#[test]
fn h2_one_bad_entry_among_good_ones_is_still_an_error() {
    let e = HostAllowlist::parse("a.example, https://b.example, c.example").unwrap_err();
    assert!(e.to_string().contains("https://b.example"), "{e}");
}

#[test]
fn h2_a_bad_entry_next_to_star_is_still_an_error() {
    assert!(HostAllowlist::parse("*, https://b.example").is_err());
}

#[test]
fn h2_error_is_a_std_error() {
    fn takes(_: &dyn std::error::Error) {}
    takes(&HostAllowlist::parse("x:1").unwrap_err());
}

#[test]
fn with_name_adds_exact_and_wildcard_entries_with_the_h2_rules() {
    let l = HostAllowlist::default()
        .with_name("Bore.Pub")
        .unwrap()
        .with_name("*.corp.example")
        .unwrap();
    assert!(l.allows("bore.pub:7835"));
    assert!(l.allows("x.corp.example"));
    assert!(!l.allows("corp.example"));
    assert!(
        HostAllowlist::default()
            .with_name("https://x.example")
            .is_err()
    );
    assert!(HostAllowlist::default().with_name("x.example:80").is_err());
}

// ---------------------------------------------------------------------------
// H4: reading the host
// ---------------------------------------------------------------------------

#[test]
fn h4_malformed_hosts_are_refused_even_for_allowed_names() {
    let l = list("mac.example");
    for h in [
        "",
        ":3117",
        "localhost:abc",
        "mac.example:abc",
        "mac.example:80x",
        "[::1",
        "[::1]x",
        "[::1]:abc",
        "[]:80",
        "l\u{f2}calhost",
        "localhost\u{7f}",
        "local host",
        "localhost\t",
    ] {
        assert!(!l.allows(h), "{h:?}");
    }
}

#[test]
fn h4_only_the_last_colon_splits_the_port_for_names() {
    // `a:b:80` is not a name with a port: the host part `a:b` is not a valid name.
    assert!(!list("a.example").allows("a:b:80"));
}

// ---------------------------------------------------------------------------
// extra_names and startup_line (H7)
// ---------------------------------------------------------------------------

#[test]
fn extra_names_keep_order_and_drop_duplicates() {
    let l = list("b.example, A.example, b.example., *.c.example, a.example");
    assert_eq!(
        l.extra_names(),
        vec!["b.example", "a.example", "*.c.example"]
    );
    let l = l
        .with_name("B.EXAMPLE")
        .unwrap()
        .with_name("d.example")
        .unwrap();
    assert_eq!(
        l.extra_names(),
        vec!["b.example", "a.example", "*.c.example", "d.example"]
    );
}

#[test]
fn h7_startup_line_without_extra_names() {
    assert_eq!(
        HostAllowlist::default().startup_line(),
        "honed: answering to localhost and IP addresses; set HONE_ALLOWED_HOSTS to add a host name"
    );
}

#[test]
fn h7_startup_line_with_one_extra_name() {
    assert_eq!(
        list("mac.tailnet.ts.net").startup_line(),
        "honed: answering to localhost, IP addresses and mac.tailnet.ts.net"
    );
}

#[test]
fn h7_startup_line_with_several_extra_names_in_order() {
    let l = list("mac.tailnet.ts.net").with_name("bore.pub").unwrap();
    assert_eq!(
        l.startup_line(),
        "honed: answering to localhost, IP addresses and mac.tailnet.ts.net, bore.pub"
    );
}

#[test]
fn h7_startup_line_with_star_is_only_the_warning() {
    assert_eq!(list("*").startup_line(), WARNING);
    assert_eq!(list("a.example,*").startup_line(), WARNING);
}

// ---------------------------------------------------------------------------
// for_daemon (H3)
// ---------------------------------------------------------------------------

#[test]
fn h3_for_daemon_adds_hone_bind_when_it_is_a_name() {
    let l = HostAllowlist::for_daemon(None, "myhost.local").unwrap();
    assert!(l.allows("myhost.local:3117"));
    assert_eq!(l.extra_names(), vec!["myhost.local"]);
    let l = HostAllowlist::for_daemon(None, "MyHost.Local").unwrap();
    assert_eq!(l.extra_names(), vec!["myhost.local"]);
}

#[test]
fn h3_for_daemon_does_not_add_ip_binds() {
    for bind in ["127.0.0.1", "0.0.0.0", "192.168.1.5", "::1", "[::1]"] {
        let l = HostAllowlist::for_daemon(None, bind).unwrap();
        assert!(l.extra_names().is_empty(), "{bind}: {:?}", l.extra_names());
        assert!(!l.allows("evil.example"), "{bind}");
    }
}

#[test]
fn h3_for_daemon_puts_allowed_hosts_before_the_bind_name() {
    let l = HostAllowlist::for_daemon(Some("a.example"), "myhost.local").unwrap();
    assert_eq!(l.extra_names(), vec!["a.example", "myhost.local"]);
}

#[test]
fn h3_for_daemon_dedups_a_bind_name_that_is_also_listed() {
    let l = HostAllowlist::for_daemon(Some("myhost.local"), "myhost.local").unwrap();
    assert_eq!(l.extra_names(), vec!["myhost.local"]);
}

#[test]
fn h2_for_daemon_reports_an_invalid_allowed_hosts_value() {
    let e = HostAllowlist::for_daemon(Some("https://x.example"), "127.0.0.1").unwrap_err();
    assert!(e.to_string().contains("https://x.example"), "{e}");
}

#[test]
fn h2_for_daemon_with_star_allows_all() {
    assert!(
        HostAllowlist::for_daemon(Some("*"), "127.0.0.1")
            .unwrap()
            .allows_all()
    );
}

// ---------------------------------------------------------------------------
// BoreTunnelManager::server_host (H3)
// ---------------------------------------------------------------------------

#[test]
fn bore_server_host_defaults_to_bore_pub() {
    assert_eq!(BoreTunnelManager::new().server_host(), "bore.pub");
}

#[test]
fn bore_server_host_is_the_given_name() {
    assert_eq!(
        BoreTunnelManager::with_server("x.example").server_host(),
        "x.example"
    );
}

#[test]
fn bore_server_host_drops_a_port() {
    assert_eq!(
        BoreTunnelManager::with_server("x.example:7835").server_host(),
        "x.example"
    );
}

// ---------------------------------------------------------------------------
// Router behaviour (H4-H6)
// ---------------------------------------------------------------------------

fn req(method: &str, uri: &str, host: Option<&str>) -> Request<Body> {
    let mut b = Request::builder().method(method).uri(uri);
    if let Some(h) = host {
        b = b.header("host", h);
    }
    if method == "POST" {
        b = b.header("content-type", "application/json");
        b.body(Body::from(r#"{"prompt":"hi"}"#)).unwrap()
    } else {
        b.body(Body::empty()).unwrap()
    }
}

async fn send(state: &AppState, request: Request<Body>) -> (StatusCode, String, Option<String>) {
    let resp = router(state.clone()).oneshot(request).await.unwrap();
    let status = resp.status();
    let ct = resp
        .headers()
        .get("content-type")
        .map(|v| v.to_str().unwrap().to_owned());
    let bytes = to_bytes(resp.into_body(), 8 * 1024 * 1024).await.unwrap();
    (status, String::from_utf8_lossy(&bytes).to_string(), ct)
}

fn refusal(host_echo: &str) -> String {
    format!(
        "Host not allowed: {host_echo}. To reach honed by this name, add it to HONE_ALLOWED_HOSTS (comma-separated) and restart honed."
    )
}

#[tokio::test]
async fn h6_refused_host_gets_403_with_the_exact_json_on_every_route() {
    let state = AppState::new(None);
    for (method, uri) in [
        ("GET", "/health"),
        ("GET", "/ui/"),
        ("GET", "/ui/sessions/abc"),
        ("GET", "/"),
        ("GET", "/openapi.json"),
        ("POST", "/run"),
        ("GET", "/agents"),
    ] {
        let (status, body, ct) = send(&state, req(method, uri, Some("evil.example:3117"))).await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{method} {uri}: {body}");
        let v: Value = serde_json::from_str(&body).unwrap_or_else(|_| panic!("{uri}: {body}"));
        assert_eq!(
            v,
            serde_json::json!({ "error": refusal("evil.example") }),
            "{uri}"
        );
        assert!(ct.unwrap_or_default().contains("json"), "{uri}");
    }
}

#[tokio::test]
async fn h6_the_echoed_name_is_lower_cased_without_port_or_trailing_dot() {
    let state = AppState::new(None);
    for host in ["EVIL.Example:3117", "evil.example.", "Evil.Example.:80"] {
        let (status, body, _) = send(&state, req("GET", "/health", Some(host))).await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{host}");
        let v: Value = serde_json::from_str(&body).unwrap();
        assert_eq!(v["error"], refusal("evil.example"), "{host}");
    }
}

#[tokio::test]
async fn h6_names_that_are_not_safe_to_echo_get_the_no_echo_message() {
    let state = AppState::new(None);
    let long = format!("{}.example", "a".repeat(300));
    for host in [
        "evil_host.example".to_owned(),
        long,
        "evilname:abc".to_owned(),
        "evil<script>.example".to_owned(),
    ] {
        let (status, body, _) = send(&state, req("GET", "/health", Some(&host))).await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{host}");
        let v: Value = serde_json::from_str(&body).unwrap();
        let msg = v["error"].as_str().unwrap();
        assert!(
            msg.starts_with("Host not allowed. To reach honed by a name, "),
            "{msg}"
        );
        assert!(msg.contains("HONE_ALLOWED_HOSTS"), "{msg}");
        assert!(!msg.contains("evil"), "{msg}");
        assert!(!msg.contains("aaaa"), "{msg}");
    }
}

#[tokio::test]
async fn h6_a_name_of_exactly_253_safe_characters_is_echoed() {
    let state = AppState::new(None);
    let name = format!(
        "{}.{}.{}.{}",
        "a".repeat(63),
        "b".repeat(63),
        "c".repeat(63),
        "d".repeat(61)
    );
    assert_eq!(name.len(), 253);
    let (_, body, _) = send(&state, req("GET", "/health", Some(&name))).await;
    let v: Value = serde_json::from_str(&body).unwrap();
    assert_eq!(v["error"], refusal(&name));
}

#[tokio::test]
async fn h4_allowed_hosts_pass_on_the_default_list() {
    let state = AppState::new(None);
    for host in [
        "localhost:3117",
        "127.0.0.1:3117",
        "[::1]:3117",
        "app.localhost",
    ] {
        let (status, body, _) = send(&state, req("GET", "/health", Some(host))).await;
        assert_eq!(status, StatusCode::OK, "{host}: {body}");
    }
}

#[tokio::test]
async fn h4_no_host_header_and_no_authority_passes() {
    let state = AppState::new(None);
    let (status, body, _) = send(&state, req("GET", "/health", None)).await;
    assert_eq!(status, StatusCode::OK, "{body}");
}

#[tokio::test]
async fn h4_uri_authority_is_used_when_host_is_missing() {
    let state = AppState::new(None);
    let (status, _, _) = send(&state, req("GET", "http://evil.example/health", None)).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    let (status, _, _) = send(&state, req("GET", "http://localhost:3117/health", None)).await;
    assert_eq!(status, StatusCode::OK);
}

#[tokio::test]
async fn h4_two_host_headers_get_403() {
    let state = AppState::new(None);
    let request = Request::builder()
        .uri("/health")
        .header("host", "localhost")
        .header("host", "localhost")
        .body(Body::empty())
        .unwrap();
    let (status, body, _) = send(&state, request).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
}

#[tokio::test]
async fn h4_malformed_host_gets_403() {
    let state = AppState::new(None);
    for host in ["localhost:abc", ":3117", "[::1"] {
        let (status, _, _) = send(&state, req("GET", "/health", Some(host))).await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{host}");
    }
}

#[tokio::test]
async fn h4_x_forwarded_host_is_ignored() {
    let state = AppState::new(None);
    let evil_host = Request::builder()
        .uri("/health")
        .header("host", "evil.example")
        .header("x-forwarded-host", "localhost")
        .body(Body::empty())
        .unwrap();
    assert_eq!(send(&state, evil_host).await.0, StatusCode::FORBIDDEN);
    let good_host = Request::builder()
        .uri("/health")
        .header("host", "localhost")
        .header("x-forwarded-host", "evil.example")
        .body(Body::empty())
        .unwrap();
    assert_eq!(send(&state, good_host).await.0, StatusCode::OK);
}

#[tokio::test]
async fn h5_a_refused_host_is_403_not_401_when_a_token_is_set() {
    let state = AppState::new(Some("secret-token".to_owned()));
    for auth in [None, Some("Bearer wrong"), Some("Bearer secret-token")] {
        let mut b = Request::builder()
            .uri("/agents")
            .header("host", "evil.example");
        if let Some(a) = auth {
            b = b.header("authorization", a);
        }
        let (status, _, _) = send(&state, b.body(Body::empty()).unwrap()).await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{auth:?}");
    }
    // An allowed host still meets the auth gate.
    let (status, _, _) = send(&state, req("GET", "/agents", Some("localhost"))).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn h5_refused_requests_do_not_use_up_the_rate_limit_bucket() {
    let limiter = RateLimiter::new(2, Duration::from_secs(60));
    let state = AppState::new(None).with_rate_limiter(limiter);
    for _ in 0..6 {
        let (status, _, _) = send(&state, req("GET", "/health", Some("evil.example"))).await;
        assert_eq!(status, StatusCode::FORBIDDEN);
    }
    // All requests here share the "unknown" bucket (no ConnectInfo): two are still allowed.
    for i in 1..=2 {
        let (status, _, _) = send(&state, req("GET", "/health", Some("localhost"))).await;
        assert_eq!(status, StatusCode::OK, "allowed request {i}");
    }
    let (status, _, _) = send(&state, req("GET", "/health", Some("localhost"))).await;
    assert_eq!(status, StatusCode::TOO_MANY_REQUESTS);
}

#[tokio::test]
async fn h5_a_refused_host_is_403_even_when_the_bucket_is_empty() {
    let limiter = RateLimiter::new(1, Duration::from_secs(60));
    let state = AppState::new(None).with_rate_limiter(limiter);
    assert_eq!(
        send(&state, req("GET", "/health", Some("localhost")))
            .await
            .0,
        StatusCode::OK
    );
    assert_eq!(
        send(&state, req("GET", "/health", Some("localhost")))
            .await
            .0,
        StatusCode::TOO_MANY_REQUESTS
    );
    assert_eq!(
        send(&state, req("GET", "/health", Some("evil.example")))
            .await
            .0,
        StatusCode::FORBIDDEN
    );
}

#[tokio::test]
async fn with_allowed_hosts_admits_a_configured_name_and_still_refuses_others() {
    let state = AppState::new(None).with_allowed_hosts(list("mac.tailnet.ts.net, *.corp.example"));
    for host in [
        "mac.tailnet.ts.net:3117",
        "MAC.tailnet.ts.net",
        "x.corp.example",
    ] {
        let (status, body, _) = send(&state, req("GET", "/health", Some(host))).await;
        assert_eq!(status, StatusCode::OK, "{host}: {body}");
    }
    for host in ["evil.example", "corp.example"] {
        let (status, _, _) = send(&state, req("GET", "/health", Some(host))).await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{host}");
    }
}

#[tokio::test]
async fn with_allowed_hosts_star_lets_everything_through() {
    let state = AppState::new(None).with_allowed_hosts(list("*"));
    let (status, _, _) = send(&state, req("GET", "/health", Some("evil.example"))).await;
    assert_eq!(status, StatusCode::OK);
}

#[tokio::test]
async fn the_default_state_allows_only_the_h1_names() {
    let state = AppState::new(None);
    assert!(!state.allowed_hosts.allows_all());
    assert!(state.allowed_hosts.extra_names().is_empty());
}

// ---------------------------------------------------------------------------
// Review fixes: unbracketed IPv6 entries, absolute-form, body cap order
// ---------------------------------------------------------------------------

#[test]
fn h2_unbracketed_ipv6_entries_are_accepted_and_change_nothing() {
    for value in [
        "::1",
        "fd7a:115c:a1e0::1",
        "mac.tailnet.ts.net, ::1",
        "::1, mac.tailnet.ts.net, fd7a:115c:a1e0::1",
    ] {
        let l = HostAllowlist::parse(value)
            .unwrap_or_else(|e| panic!("{value:?} should be accepted: {e}"));
        assert!(!l.allows_all(), "{value:?}");
        assert!(!l.allows("evil.example"), "{value:?}");
        assert!(l.allows("[::1]:3117"), "{value:?}");
        assert!(l.allows("localhost"), "{value:?}");
    }
    let l = HostAllowlist::parse("mac.tailnet.ts.net, ::1").unwrap();
    assert!(l.allows("mac.tailnet.ts.net:443"));
    assert!(HostAllowlist::default().with_name("::1").is_ok());
}

#[tokio::test]
async fn h4_absolute_form_authority_must_be_allowed_even_when_host_is_allowed() {
    let state = AppState::new(None);
    let evil_uri = req("GET", "http://evil.example/health", Some("localhost"));
    assert_eq!(send(&state, evil_uri).await.0, StatusCode::FORBIDDEN);
    let evil_host = req("GET", "http://localhost/health", Some("evil.example"));
    assert_eq!(send(&state, evil_host).await.0, StatusCode::FORBIDDEN);
    let both_ok = req(
        "GET",
        "http://localhost:3117/health",
        Some("localhost:3117"),
    );
    assert_eq!(send(&state, both_ok).await.0, StatusCode::OK);
}

#[tokio::test]
async fn h4_absolute_form_authority_is_checked_against_the_configured_names() {
    let state = AppState::new(None).with_allowed_hosts(list("mac.tailnet.ts.net"));
    let ok = req(
        "GET",
        "http://mac.tailnet.ts.net/health",
        Some("mac.tailnet.ts.net"),
    );
    assert_eq!(send(&state, ok).await.0, StatusCode::OK);
    let mixed = req(
        "GET",
        "http://mac.tailnet.ts.net/health",
        Some("evil.example"),
    );
    assert_eq!(send(&state, mixed).await.0, StatusCode::FORBIDDEN);
}

#[tokio::test]
async fn h5_the_body_cap_wins_over_the_host_check() {
    let state = AppState::new(None);
    let request = Request::builder()
        .method("POST")
        .uri("/run")
        .header("host", "evil.example")
        .header("content-type", "application/json")
        .header("content-length", (HONE_MAX_BODY_BYTES + 1).to_string())
        .body(Body::from(r#"{"prompt":"hi"}"#))
        .unwrap();
    let (status, _, _) = send(&state, request).await;
    assert_eq!(status, StatusCode::PAYLOAD_TOO_LARGE);
}

#[tokio::test]
async fn h5_a_refused_host_with_a_body_at_the_cap_is_still_403() {
    let state = AppState::new(None);
    let request = Request::builder()
        .method("POST")
        .uri("/run")
        .header("host", "evil.example")
        .header("content-type", "application/json")
        .header("content-length", HONE_MAX_BODY_BYTES.to_string())
        .body(Body::from(r#"{"prompt":"hi"}"#))
        .unwrap();
    let (status, _, _) = send(&state, request).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
}
