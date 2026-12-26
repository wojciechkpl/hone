#![allow(clippy::expect_used, clippy::unwrap_used, clippy::panic)]
//! docs/plans/desktop-parse-errors-spec.md: `DesktopConfig::load_from` moves an
//! unparseable `desktop.json` aside instead of letting the next save overwrite it.
//! `load_from` does not exist yet, so this file fails to compile (the red state).

use hone_desktop_core::config::{DaemonMode, DesktopConfig, LEGACY_SIDECAR_NAME};

fn siblings(dir: &std::path::Path) -> Vec<String> {
    let mut v: Vec<String> = std::fs::read_dir(dir)
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    v.sort();
    v
}

#[test]
fn invalid_json_gives_the_default_and_moves_the_original_aside() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("desktop.json");
    let bad = b"{\n  \"daemons\": [{\"name\": \"a\", \"kind\": \"external\", \"url\": \"http://x\", \"token\": \"ghp_FAKE_TOKEN_123\"},]\n}\n";
    std::fs::write(&path, bad).unwrap();

    let cfg = DesktopConfig::load_from(&path);

    assert!(cfg.daemons.is_empty() && cfg.daemon.is_none() && cfg.active.is_none());
    assert!(!path.exists(), "the bad file must be moved away");
    let moved: Vec<String> = siblings(dir.path())
        .into_iter()
        .filter(|n| n.starts_with("desktop.json.unreadable-"))
        .collect();
    assert_eq!(moved.len(), 1, "{:?}", siblings(dir.path()));
    assert_eq!(std::fs::read(dir.path().join(&moved[0])).unwrap(), bad);
    assert_eq!(siblings(dir.path()).len(), 1, "no other files appear");
    let suffix = moved[0].trim_start_matches("desktop.json.unreadable-");
    assert!(
        !suffix.is_empty() && suffix.chars().all(|c| c.is_ascii_digit()),
        "suffix is unix seconds: {suffix}"
    );
}

#[test]
fn a_save_after_a_bad_load_does_not_destroy_the_original() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("desktop.json");
    let bad = b"not json at all";
    std::fs::write(&path, bad).unwrap();

    let _ = DesktopConfig::load_from(&path);
    std::fs::write(&path, b"{}").unwrap(); // what a later save() would do

    let kept = siblings(dir.path())
        .into_iter()
        .find(|n| n.starts_with("desktop.json.unreadable-"))
        .expect("backup exists");
    assert_eq!(std::fs::read(dir.path().join(kept)).unwrap(), bad);
}

#[test]
fn missing_file_gives_the_default_and_creates_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("desktop.json");

    let cfg = DesktopConfig::load_from(&path);

    assert!(cfg.daemons.is_empty() && cfg.active.is_none());
    assert!(
        siblings(dir.path()).is_empty(),
        "{:?}",
        siblings(dir.path())
    );
}

#[test]
fn valid_file_loads_and_migrates_the_legacy_field() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("desktop.json");
    std::fs::write(&path, r#"{"daemon": {"kind": "sidecar"}}"#).unwrap();

    let cfg = DesktopConfig::load_from(&path);

    assert!(cfg.daemon.is_none(), "legacy field migrated");
    assert_eq!(cfg.daemons.len(), 1);
    assert_eq!(cfg.daemons[0].name, LEGACY_SIDECAR_NAME);
    assert_eq!(cfg.daemons[0].mode, DaemonMode::Sidecar);
    assert_eq!(cfg.active.as_deref(), Some(LEGACY_SIDECAR_NAME));
    assert_eq!(siblings(dir.path()), vec!["desktop.json".to_string()]);
}

#[test]
fn valid_file_with_profiles_loads_unchanged() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("desktop.json");
    std::fs::write(
        &path,
        r#"{"daemons":[{"name":"box","kind":"external","url":"http://h:1","token":null}],"active":"box"}"#,
    )
    .unwrap();

    let cfg = DesktopConfig::load_from(&path);

    assert_eq!(cfg.active.as_deref(), Some("box"));
    assert_eq!(cfg.daemons.len(), 1);
    assert_eq!(siblings(dir.path()), vec!["desktop.json".to_string()]);
}

#[test]
fn invalid_utf8_is_moved_aside_like_invalid_json() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("desktop.json");
    let bad: &[u8] = b"{\"daemons\": [{\"name\": \"\xff\"}]}";
    std::fs::write(&path, bad).unwrap();

    let cfg = DesktopConfig::load_from(&path);

    assert!(cfg.daemons.is_empty() && cfg.daemon.is_none() && cfg.active.is_none());
    assert!(!path.exists(), "the unreadable file must be moved away");
    let moved: Vec<String> = siblings(dir.path())
        .into_iter()
        .filter(|n| n.starts_with("desktop.json.unreadable-"))
        .collect();
    assert_eq!(moved.len(), 1, "{:?}", siblings(dir.path()));
    assert_eq!(std::fs::read(dir.path().join(&moved[0])).unwrap(), bad);
    assert_eq!(siblings(dir.path()).len(), 1, "no other files appear");
    let suffix = moved[0].trim_start_matches("desktop.json.unreadable-");
    assert!(
        !suffix.is_empty() && suffix.chars().all(|c| c.is_ascii_digit()),
        "suffix is unix seconds: {suffix}"
    );
}

#[test]
fn leading_utf8_bom_is_accepted_and_nothing_is_moved_aside() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("desktop.json");
    let mut body = vec![0xEF, 0xBB, 0xBF];
    body.extend_from_slice(
        br#"{"daemons":[{"name":"box","kind":"external","url":"http://h:1","token":null}],"active":"box"}"#,
    );
    std::fs::write(&path, &body).unwrap();

    let cfg = DesktopConfig::load_from(&path);

    assert_eq!(cfg.active.as_deref(), Some("box"));
    assert_eq!(cfg.daemons.len(), 1);
    assert_eq!(cfg.daemons[0].name, "box");
    assert_eq!(siblings(dir.path()), vec!["desktop.json".to_string()]);
    assert_eq!(std::fs::read(&path).unwrap(), body, "file untouched");
}
