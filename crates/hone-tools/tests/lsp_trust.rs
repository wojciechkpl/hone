#![cfg(unix)]
//! docs/plans/lsp-trust-spec.md, section 1 and the in-process part of section 3:
//! `server_command`, `find_on_path` and `UnavailableLspBridge`.

#![allow(clippy::expect_used, clippy::unwrap_used, clippy::panic)]

use std::ffi::OsString;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use hone_sandbox::NullSandbox;
use hone_tools::lsp::{
    Language, LspBridge, LspCodeActionTool, LspDiagnosticsTool, LspHoverTool, UnavailableLspBridge,
    find_on_path, find_server, server_command,
};
use hone_tools::{Tool, ToolContext, ToolError, ToolInput};
use serde_json::json;

const REASON: &str = "language server not started: /repo is not trusted; add it to [mcp] trusted_projects in the user config.toml";

// ---------------------------------------------------------------------------
// server_command
// ---------------------------------------------------------------------------

#[test]
fn server_command_names_the_server_for_each_language() {
    assert_eq!(server_command(Language::Rust), Some("rust-analyzer"));
    assert_eq!(server_command(Language::Python), Some("pyright-langserver"));
    assert_eq!(
        server_command(Language::TypeScript),
        Some("typescript-language-server")
    );
    assert_eq!(
        server_command(Language::JavaScript),
        Some("typescript-language-server")
    );
    assert_eq!(server_command(Language::Go), Some("gopls"));
}

#[test]
fn server_command_is_none_for_other_languages() {
    for l in [
        Language::Java,
        Language::C,
        Language::Cpp,
        Language::Unknown,
    ] {
        assert_eq!(server_command(l), None, "{l:?}");
    }
}

#[test]
fn server_command_is_reexported_at_the_crate_root() {
    assert_eq!(hone_tools::server_command(Language::Go), Some("gopls"));
}

// ---------------------------------------------------------------------------
// find_on_path
// ---------------------------------------------------------------------------

fn make_file(dir: &Path, name: &str, mode: u32) -> PathBuf {
    let p = dir.join(name);
    std::fs::write(&p, "#!/bin/sh\n").unwrap();
    std::fs::set_permissions(&p, std::fs::Permissions::from_mode(mode)).unwrap();
    p
}

fn path_of(dirs: &[&Path]) -> OsString {
    std::env::join_paths(dirs).unwrap()
}

#[test]
fn find_on_path_returns_the_first_executable_in_path_order() {
    let a = tempfile::tempdir().unwrap();
    let b = tempfile::tempdir().unwrap();
    let in_a = make_file(a.path(), "rust-analyzer", 0o755);
    let _in_b = make_file(b.path(), "rust-analyzer", 0o755);
    let found = find_on_path("rust-analyzer", Some(&path_of(&[a.path(), b.path()])));
    assert_eq!(found, Some(in_a));
    let found = find_on_path("rust-analyzer", Some(&path_of(&[b.path(), a.path()])));
    assert_eq!(found, Some(b.path().join("rust-analyzer")));
}

#[test]
fn find_on_path_skips_a_file_without_an_execute_bit() {
    let a = tempfile::tempdir().unwrap();
    let b = tempfile::tempdir().unwrap();
    make_file(a.path(), "gopls", 0o644);
    let in_b = make_file(b.path(), "gopls", 0o755);
    assert_eq!(
        find_on_path("gopls", Some(&path_of(&[a.path(), b.path()]))),
        Some(in_b)
    );
    assert_eq!(find_on_path("gopls", Some(&path_of(&[a.path()]))), None);
}

#[test]
fn find_on_path_accepts_any_execute_bit() {
    let a = tempfile::tempdir().unwrap();
    let p = make_file(a.path(), "gopls", 0o100);
    assert_eq!(find_on_path("gopls", Some(&path_of(&[a.path()]))), Some(p));
}

#[test]
fn find_on_path_skips_a_directory_with_the_commands_name() {
    let a = tempfile::tempdir().unwrap();
    let b = tempfile::tempdir().unwrap();
    std::fs::create_dir(a.path().join("gopls")).unwrap();
    let in_b = make_file(b.path(), "gopls", 0o755);
    assert_eq!(
        find_on_path("gopls", Some(&path_of(&[a.path(), b.path()]))),
        Some(in_b)
    );
    assert_eq!(find_on_path("gopls", Some(&path_of(&[a.path()]))), None);
}

#[test]
fn find_on_path_skips_empty_and_relative_entries() {
    let relative_holder = tempfile::tempdir().unwrap();
    let absolute_holder = tempfile::tempdir().unwrap();
    make_file(relative_holder.path(), "rust-analyzer", 0o755);
    let real = make_file(absolute_holder.path(), "rust-analyzer", 0o755);

    // A relative entry that, from the test's cwd, leads to the first tempdir:
    // "../" once per normal component of the canonical cwd, then the tempdir's
    // canonical path without its leading "/". Nothing is created in the cwd.
    let cwd = std::fs::canonicalize(std::env::current_dir().unwrap()).unwrap();
    let ups = cwd
        .components()
        .filter(|c| matches!(c, std::path::Component::Normal(_)))
        .count();
    let target = std::fs::canonicalize(relative_holder.path()).unwrap();
    let mut relative = PathBuf::new();
    for _ in 0..ups {
        relative.push("..");
    }
    relative.push(target.strip_prefix("/").unwrap());
    assert!(relative.is_relative());
    // Prove the entry would work if it were not skipped.
    let resolved = relative.join("rust-analyzer");
    assert!(
        resolved.is_file(),
        "{} does not resolve",
        resolved.display()
    );
    assert_ne!(
        std::fs::metadata(&resolved).unwrap().permissions().mode() & 0o111,
        0
    );

    let mut value = OsString::from(":");
    value.push(&relative);
    value.push(":.:");
    value.push(absolute_holder.path());
    assert_eq!(find_on_path("rust-analyzer", Some(&value)), Some(real));

    // Only empty and relative entries: nothing.
    let mut only = OsString::from(":.:");
    only.push(&relative);
    assert_eq!(find_on_path("rust-analyzer", Some(&only)), None);
}

#[test]
fn find_on_path_is_none_when_the_variable_is_missing_or_has_no_match() {
    assert_eq!(find_on_path("rust-analyzer", None), None);
    let a = tempfile::tempdir().unwrap();
    make_file(a.path(), "gopls", 0o755);
    assert_eq!(
        find_on_path("rust-analyzer", Some(&path_of(&[a.path()]))),
        None
    );
    assert_eq!(
        find_on_path("rust-analyzer", Some(OsString::new().as_os_str())),
        None
    );
}

// ---------------------------------------------------------------------------
// UnavailableLspBridge
// ---------------------------------------------------------------------------

fn ctx() -> ToolContext {
    ToolContext {
        sandbox: Arc::new(NullSandbox),
        sandbox_policy: Arc::new(hone_sandbox::SandboxPolicy::permissive()),
        working_dir: PathBuf::from("/"),
        read_filter: None,
    }
}

fn other_message(err: ToolError) -> String {
    match err {
        ToolError::Other(m) => m,
        other => panic!("expected ToolError::Other, got {other:?}"),
    }
}

#[tokio::test]
async fn unavailable_bridge_fails_diagnostics_hover_and_code_actions_with_the_reason() {
    let b = UnavailableLspBridge::new(REASON);
    let file = Path::new("/repo/src/main.rs");
    assert!(
        other_message(b.diagnostics(file).await.unwrap_err()).contains(REASON),
        "diagnostics"
    );
    assert!(
        other_message(b.hover(file, 1, 1).await.unwrap_err()).contains(REASON),
        "hover"
    );
    assert!(
        other_message(b.code_actions(file, 1, 1).await.unwrap_err()).contains(REASON),
        "code_actions"
    );
}

#[tokio::test]
async fn unavailable_bridge_accepts_a_string_reason() {
    let b = UnavailableLspBridge::new(String::from("because"));
    let m = other_message(b.diagnostics(Path::new("x.rs")).await.unwrap_err());
    assert!(m.contains("because"), "{m}");
}

#[tokio::test]
async fn lsp_tools_over_the_unavailable_bridge_return_an_error_containing_the_reason() {
    let bridge: Arc<dyn LspBridge> = Arc::new(UnavailableLspBridge::new(REASON));
    let diag = LspDiagnosticsTool::new(bridge.clone());
    let hover = LspHoverTool::new(bridge.clone());
    let actions = LspCodeActionTool::new(bridge);
    let input = || ToolInput::new(json!({ "file": "src/main.rs", "line": 1, "col": 1 }));

    for (tool, name) in [
        (&diag as &dyn Tool, "lsp_diagnostics"),
        (&hover as &dyn Tool, "lsp_hover"),
        (&actions as &dyn Tool, "lsp_code_actions"),
    ] {
        let err = tool.call(input(), &ctx()).await.unwrap_err();
        assert!(err.to_string().contains(REASON), "{name}: {err}");
    }
}

#[test]
fn unavailable_bridge_is_reexported_at_the_crate_root() {
    let _ = hone_tools::UnavailableLspBridge::new("x");
    let _ = hone_tools::find_on_path("x", None);
}

// ---------------------------------------------------------------------------
// find_server (review fix, round 2): rustup's proxy only counts when the component exists
// ---------------------------------------------------------------------------

/// A bin folder holding a fake `rustup` and a `rust-analyzer` that is a symlink to it.
fn proxy_symlink_dir() -> tempfile::TempDir {
    let d = tempfile::tempdir().unwrap();
    make_file(d.path(), "rustup", 0o755);
    std::os::unix::fs::symlink(d.path().join("rustup"), d.path().join("rust-analyzer")).unwrap();
    d
}

/// Same, but `rust-analyzer` is a hard link to `rustup`.
fn proxy_hardlink_dir() -> tempfile::TempDir {
    let d = tempfile::tempdir().unwrap();
    make_file(d.path(), "rustup", 0o755);
    std::fs::hard_link(d.path().join("rustup"), d.path().join("rust-analyzer")).unwrap();
    d
}

/// A rustup home with one toolchain; `component` says whether (and how) it has
/// `bin/rust-analyzer`: `None` = absent, `Some(mode)` = a regular file with that mode.
fn rustup_home(component: Option<u32>) -> tempfile::TempDir {
    let h = tempfile::tempdir().unwrap();
    let bin = h.path().join("toolchains/stable-aarch64-apple-darwin/bin");
    std::fs::create_dir_all(&bin).unwrap();
    make_file(&bin, "rustc", 0o755);
    if let Some(mode) = component {
        make_file(&bin, "rust-analyzer", mode);
    }
    h
}

#[test]
fn find_server_for_other_languages_is_find_on_path() {
    let a = tempfile::tempdir().unwrap();
    let b = tempfile::tempdir().unwrap();
    make_file(a.path(), "gopls", 0o644);
    make_file(b.path(), "gopls", 0o755);
    make_file(b.path(), "typescript-language-server", 0o755);
    let path = path_of(&[a.path(), b.path()]);
    for lang in [
        Language::Go,
        Language::TypeScript,
        Language::JavaScript,
        Language::Python,
    ] {
        let cmd = server_command(lang).unwrap();
        assert_eq!(
            find_server(lang, Some(&path), None),
            find_on_path(cmd, Some(&path)),
            "{lang:?}"
        );
    }
    assert_eq!(
        find_server(Language::Go, Some(&path), None),
        Some(b.path().join("gopls"))
    );
    assert_eq!(find_server(Language::Go, None, None), None);
}

#[test]
fn find_server_for_a_language_without_a_server_is_none() {
    let a = tempfile::tempdir().unwrap();
    make_file(a.path(), "gopls", 0o755);
    assert_eq!(
        find_server(Language::Unknown, Some(&path_of(&[a.path()])), None),
        None
    );
    assert_eq!(
        find_server(Language::Java, Some(&path_of(&[a.path()])), None),
        None
    );
}

#[test]
fn find_server_finds_a_plain_rust_analyzer_whatever_rustup_home_is() {
    let a = tempfile::tempdir().unwrap();
    let ra = make_file(a.path(), "rust-analyzer", 0o755);
    let path = path_of(&[a.path()]);
    assert_eq!(
        find_server(Language::Rust, Some(&path), None),
        Some(ra.clone())
    );
    let empty_home = rustup_home(None);
    assert_eq!(
        find_server(Language::Rust, Some(&path), Some(empty_home.path())),
        Some(ra)
    );
}

#[test]
fn find_server_ignores_a_neighbouring_rustup_that_is_a_different_file() {
    let a = tempfile::tempdir().unwrap();
    make_file(a.path(), "rustup", 0o755);
    let ra = make_file(a.path(), "rust-analyzer", 0o755);
    assert_eq!(
        find_server(Language::Rust, Some(&path_of(&[a.path()])), None),
        Some(ra)
    );
}

#[test]
fn find_server_ignores_a_symlink_to_a_file_not_named_rustup() {
    let a = tempfile::tempdir().unwrap();
    make_file(a.path(), "real-ra", 0o755);
    std::os::unix::fs::symlink(a.path().join("real-ra"), a.path().join("rust-analyzer")).unwrap();
    assert_eq!(
        find_server(Language::Rust, Some(&path_of(&[a.path()])), None),
        Some(a.path().join("rust-analyzer"))
    );
}

#[test]
fn find_server_finds_a_symlink_proxy_only_when_a_toolchain_has_the_component() {
    let bin = proxy_symlink_dir();
    let path = path_of(&[bin.path()]);
    let with = rustup_home(Some(0o755));
    assert_eq!(
        find_server(Language::Rust, Some(&path), Some(with.path())),
        Some(bin.path().join("rust-analyzer"))
    );
    let without = rustup_home(None);
    assert_eq!(
        find_server(Language::Rust, Some(&path), Some(without.path())),
        None
    );
}

#[test]
fn find_server_finds_a_hard_link_proxy_only_when_a_toolchain_has_the_component() {
    let bin = proxy_hardlink_dir();
    let path = path_of(&[bin.path()]);
    let with = rustup_home(Some(0o755));
    assert_eq!(
        find_server(Language::Rust, Some(&path), Some(with.path())),
        Some(bin.path().join("rust-analyzer"))
    );
    let without = rustup_home(None);
    assert_eq!(
        find_server(Language::Rust, Some(&path), Some(without.path())),
        None
    );
}

#[test]
fn find_server_never_counts_a_proxy_without_a_rustup_home() {
    for bin in [proxy_symlink_dir(), proxy_hardlink_dir()] {
        assert_eq!(
            find_server(Language::Rust, Some(&path_of(&[bin.path()])), None),
            None
        );
    }
}

#[test]
fn find_server_does_not_count_a_non_executable_toolchain_rust_analyzer() {
    let bin = proxy_symlink_dir();
    let path = path_of(&[bin.path()]);
    let home = rustup_home(Some(0o644));
    assert_eq!(
        find_server(Language::Rust, Some(&path), Some(home.path())),
        None
    );
}

#[test]
fn find_server_does_not_count_a_directory_named_rust_analyzer_in_a_toolchain() {
    let bin = proxy_symlink_dir();
    let home = rustup_home(None);
    std::fs::create_dir_all(
        home.path()
            .join("toolchains/stable-aarch64-apple-darwin/bin/rust-analyzer"),
    )
    .unwrap();
    assert_eq!(
        find_server(
            Language::Rust,
            Some(&path_of(&[bin.path()])),
            Some(home.path())
        ),
        None
    );
}

#[test]
fn find_server_counts_the_component_in_any_toolchain() {
    let bin = proxy_symlink_dir();
    let home = rustup_home(None);
    let other = home.path().join("toolchains/nightly-2026-01-01/bin");
    std::fs::create_dir_all(&other).unwrap();
    make_file(&other, "rust-analyzer", 0o755);
    assert_eq!(
        find_server(
            Language::Rust,
            Some(&path_of(&[bin.path()])),
            Some(home.path())
        ),
        Some(bin.path().join("rust-analyzer"))
    );
}

#[test]
fn find_server_without_a_path_or_a_toolchains_folder_is_none() {
    assert_eq!(find_server(Language::Rust, None, None), None);
    let bin = proxy_symlink_dir();
    let empty = tempfile::tempdir().unwrap();
    assert_eq!(
        find_server(
            Language::Rust,
            Some(&path_of(&[bin.path()])),
            Some(empty.path())
        ),
        None
    );
}

#[test]
fn find_server_runs_nothing_to_decide() {
    // A proxy that would leave a marker if it were ever executed.
    let bin = tempfile::tempdir().unwrap();
    let marker = bin.path().join("ran");
    let script = format!("#!/bin/sh\ntouch '{}'\n", marker.display());
    let p = bin.path().join("rustup");
    std::fs::write(&p, script).unwrap();
    std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).unwrap();
    std::os::unix::fs::symlink(&p, bin.path().join("rust-analyzer")).unwrap();
    let home = rustup_home(Some(0o755));
    let _ = find_server(
        Language::Rust,
        Some(&path_of(&[bin.path()])),
        Some(home.path()),
    );
    std::thread::sleep(std::time::Duration::from_millis(200));
    assert!(!marker.exists());
}

#[test]
fn find_server_is_reexported_at_the_crate_root() {
    assert_eq!(hone_tools::find_server(Language::Rust, None, None), None);
}
