#![allow(clippy::expect_used, clippy::unwrap_used, clippy::panic)]
//! docs/plans/debug-redact-spec.md: `Debug` output hides honed bearer tokens in the desktop
//! app's public types (7 and 9 of the spec table) and in the containers that hold them.

use hone_desktop_core::config::{DaemonMode, DaemonProfile, DesktopConfig};
use hone_desktop_core::supervisor::SidecarInfo;

const SECRET: &str = "tok-test-SECRET-1234";

fn external(token: Option<&str>) -> DaemonMode {
    DaemonMode::External {
        url: "http://mac.tailnet.ts.net:3117".to_owned(),
        token: token.map(str::to_owned),
    }
}

// -- 7. DaemonMode::External ----------------------------------------------------------------

#[test]
fn external_mode_debug_hides_the_token_and_keeps_the_url() {
    let m = external(Some(SECRET));
    for out in [format!("{m:?}"), format!("{m:#?}")] {
        assert!(!out.contains(SECRET), "{out}");
        assert!(out.contains("External"), "{out}");
        assert!(out.contains("token: Some(<redacted>)"), "{out}");
        assert!(out.contains("http://mac.tailnet.ts.net:3117"), "{out}");
    }
}

#[test]
fn external_mode_debug_prints_none_as_none() {
    let out = format!("{:?}", external(None));
    assert!(out.contains("token: None"), "{out}");
    assert!(!out.contains("<redacted>"), "{out}");
}

#[test]
fn sidecar_mode_debug_is_unchanged() {
    assert_eq!(format!("{:?}", DaemonMode::Sidecar), "Sidecar");
}

#[test]
fn external_mode_serialization_and_equality_use_the_real_token() {
    let json = serde_json::to_string(&external(Some(SECRET))).unwrap();
    assert!(json.contains(SECRET), "{json}");
    assert_ne!(external(Some("a")), external(Some("b")));
    assert_eq!(external(Some("a")), external(Some("a")));
}

// -- 9. SidecarInfo -------------------------------------------------------------------------

fn sidecar(token: Option<&str>) -> SidecarInfo {
    SidecarInfo {
        url: "http://127.0.0.1:3117".to_owned(),
        port: 3117,
        pid: 4242,
        bearer_token: token.map(str::to_owned),
    }
}

#[test]
fn sidecar_info_debug_hides_the_token_and_keeps_other_fields() {
    let s = sidecar(Some(SECRET));
    for out in [format!("{s:?}"), format!("{s:#?}")] {
        assert!(!out.contains(SECRET), "{out}");
        assert!(out.contains("SidecarInfo"), "{out}");
        assert!(out.contains("bearer_token: Some(<redacted>)"), "{out}");
        assert!(out.contains("http://127.0.0.1:3117"), "{out}");
        assert!(out.contains("3117"), "{out}");
        assert!(out.contains("4242"), "{out}");
    }
}

#[test]
fn sidecar_info_debug_prints_none_as_none() {
    let out = format!("{:?}", sidecar(None));
    assert!(out.contains("bearer_token: None"), "{out}");
}

#[test]
fn sidecar_info_serialization_still_writes_the_real_token() {
    let json = serde_json::to_string(&sidecar(Some(SECRET))).unwrap();
    assert!(json.contains(SECRET), "{json}");
}

// -- containers -----------------------------------------------------------------------------

#[test]
fn daemon_profile_and_desktop_config_debug_hide_the_token() {
    let profile = DaemonProfile {
        name: "phone box".to_owned(),
        mode: external(Some(SECRET)),
    };
    let cfg = DesktopConfig {
        daemons: vec![profile.clone()],
        active: Some("phone box".to_owned()),
        ..DesktopConfig::default()
    };
    for out in [
        format!("{profile:?}"),
        format!("{profile:#?}"),
        format!("{cfg:?}"),
        format!("{cfg:#?}"),
    ] {
        assert!(!out.contains(SECRET), "{out}");
        assert!(out.contains("<redacted>"), "{out}");
        assert!(out.contains("phone box"), "{out}");
        assert!(out.contains("http://mac.tailnet.ts.net:3117"), "{out}");
    }
}

#[test]
fn desktop_config_serialization_still_writes_the_real_token() {
    let cfg = DesktopConfig {
        daemons: vec![DaemonProfile {
            name: "p".to_owned(),
            mode: external(Some(SECRET)),
        }],
        ..DesktopConfig::default()
    };
    let json = serde_json::to_string(&cfg).unwrap();
    assert!(json.contains(SECRET), "{json}");
}
