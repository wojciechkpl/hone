#![allow(clippy::expect_used, clippy::unwrap_used, clippy::panic)]
//! Red-phase tests for `docs/plans/project-mcp-trust-spec.md` (hone-config part):
//! `[mcp] trusted_projects` in the user config, `project_is_trusted`, and
//! `McpConfig::load_for_project`.

use std::path::{Path, PathBuf};

use hone_config::McpConfig;
use hone_config::mcp::{McpLoad, project_is_trusted};
use hone_config::resolve::{ConfigLayer, resolve};

const USER_PATH: &str = "/home/u/.config/hone/config.toml";
const PROJECT_PATH: &str = "/repo/.hone/config.toml";

fn env_home(home: Option<&'static str>) -> impl Fn(&str) -> Option<String> {
    move |k: &str| {
        if k == "HOME" {
            home.map(str::to_owned)
        } else {
            None
        }
    }
}

fn layer(path: &str, raw: &str) -> ConfigLayer {
    ConfigLayer::from_toml(path, raw).unwrap_or_else(|e| panic!("fixture should parse: {e}\n{raw}"))
}

// ---------- config + resolve ----------

#[test]
fn test_mcp_table_when_absolute_and_tilde_entries_should_resolve_with_home_expanded() {
    let user = layer(
        USER_PATH,
        "[mcp]\ntrusted_projects = [\"~/work/hone\", \"/srv/repos/tool\", \"~\"]\n",
    );
    let e = resolve(Some(&user), None, None, &env_home(Some("/home/u"))).unwrap();
    assert_eq!(
        e.mcp_trusted_projects,
        vec![
            PathBuf::from("/home/u/work/hone"),
            PathBuf::from("/srv/repos/tool"),
            PathBuf::from("/home/u"),
        ]
    );
    assert!(e.warnings.is_empty(), "{:?}", e.warnings);
}

#[test]
fn test_mcp_table_when_absent_should_give_empty_trusted_list() {
    let user = layer(USER_PATH, "");
    let e = resolve(Some(&user), None, None, &env_home(Some("/home/u"))).unwrap();
    assert!(e.mcp_trusted_projects.is_empty());
}

#[test]
fn test_mcp_table_when_entry_is_relative_should_drop_it_with_a_warning() {
    let user = layer(
        USER_PATH,
        "[mcp]\ntrusted_projects = [\"work/hone\", \"/abs/ok\"]\n",
    );
    let e = resolve(Some(&user), None, None, &env_home(Some("/home/u"))).unwrap();
    assert_eq!(e.mcp_trusted_projects, vec![PathBuf::from("/abs/ok")]);
    assert!(
        e.warnings.iter().any(|w| w.path == Path::new(USER_PATH)
            && w.message.contains("work/hone")
            && w.message.contains("is not an absolute path; ignored")),
        "{:?}",
        e.warnings
    );
}

#[test]
fn test_mcp_table_when_home_unset_should_drop_tilde_entries_with_a_warning() {
    let user = layer(
        USER_PATH,
        "[mcp]\ntrusted_projects = [\"~/work/hone\", \"/abs/ok\"]\n",
    );
    let e = resolve(Some(&user), None, None, &env_home(None)).unwrap();
    assert_eq!(e.mcp_trusted_projects, vec![PathBuf::from("/abs/ok")]);
    assert!(
        e.warnings.iter().any(|w| w.message.contains("~/work/hone")),
        "{:?}",
        e.warnings
    );
}

#[test]
fn test_mcp_table_when_in_project_config_should_be_ignored_with_a_warning() {
    let project = layer(PROJECT_PATH, "[mcp]\ntrusted_projects = [\"/repo\"]\n");
    let e = resolve(None, Some(&project), None, &env_home(Some("/home/u"))).unwrap();
    assert!(
        e.mcp_trusted_projects.is_empty(),
        "{:?}",
        e.mcp_trusted_projects
    );
    assert!(
        e.warnings.iter().any(|w| w.path == Path::new(PROJECT_PATH)
            && w.message.contains(
                "[mcp] is ignored in a project config (a repository must not mark itself trusted; set it in the user config)"
            )),
        "{:?}",
        e.warnings
    );
}

#[test]
fn test_mcp_table_when_project_lists_itself_and_user_lists_other_should_use_user_only() {
    let user = layer(USER_PATH, "[mcp]\ntrusted_projects = [\"/other\"]\n");
    let project = layer(PROJECT_PATH, "[mcp]\ntrusted_projects = [\"/repo\"]\n");
    let e = resolve(
        Some(&user),
        Some(&project),
        None,
        &env_home(Some("/home/u")),
    )
    .unwrap();
    assert_eq!(e.mcp_trusted_projects, vec![PathBuf::from("/other")]);
}

#[test]
fn test_mcp_table_when_unknown_key_should_be_a_config_error() {
    let err = ConfigLayer::from_toml(USER_PATH, "[mcp]\ntrusted_projects = []\nbogus = 1\n");
    assert!(err.is_err(), "unknown key in [mcp] must be rejected");
}

// ---------- project_is_trusted ----------

#[test]
fn test_project_is_trusted_when_dir_equals_entry_should_be_true() {
    let t = tempfile::tempdir().unwrap();
    let repo = t.path().join("repo");
    std::fs::create_dir_all(&repo).unwrap();
    assert!(project_is_trusted(&repo, std::slice::from_ref(&repo)));
}

#[test]
fn test_project_is_trusted_when_dir_is_below_entry_should_be_true() {
    let t = tempfile::tempdir().unwrap();
    let sub = t.path().join("repo/sub/deeper");
    std::fs::create_dir_all(&sub).unwrap();
    assert!(project_is_trusted(&sub, &[t.path().join("repo")]));
}

#[test]
fn test_project_is_trusted_when_sibling_shares_a_prefix_should_be_false() {
    let t = tempfile::tempdir().unwrap();
    let repo = t.path().join("repo");
    let repo2 = t.path().join("repo2");
    std::fs::create_dir_all(&repo).unwrap();
    std::fs::create_dir_all(&repo2).unwrap();
    assert!(!project_is_trusted(&repo2, &[repo]));
}

#[test]
fn test_project_is_trusted_when_dir_is_above_entry_should_be_false() {
    let t = tempfile::tempdir().unwrap();
    let sub = t.path().join("repo/sub");
    std::fs::create_dir_all(&sub).unwrap();
    assert!(!project_is_trusted(&t.path().join("repo"), &[sub]));
}

#[cfg(unix)]
#[test]
fn test_project_is_trusted_when_entry_is_a_symlink_to_the_dir_should_be_true() {
    let t = tempfile::tempdir().unwrap();
    let real = t.path().join("real/sub");
    std::fs::create_dir_all(&real).unwrap();
    let link = t.path().join("link");
    std::os::unix::fs::symlink(t.path().join("real"), &link).unwrap();
    // entry via the link, dir via the real path, and the other way round
    assert!(project_is_trusted(&real, std::slice::from_ref(&link)));
    assert!(project_is_trusted(
        &link.join("sub"),
        &[t.path().join("real")]
    ));
}

#[test]
fn test_project_is_trusted_when_entry_does_not_exist_should_skip_it() {
    let t = tempfile::tempdir().unwrap();
    let repo = t.path().join("repo");
    std::fs::create_dir_all(&repo).unwrap();
    let list = [t.path().join("missing"), repo.clone()];
    assert!(
        project_is_trusted(&repo, &list),
        "a later valid entry still counts"
    );
    assert!(!project_is_trusted(&repo, &[t.path().join("missing")]));
}

#[test]
fn test_project_is_trusted_when_list_is_empty_should_be_false() {
    let t = tempfile::tempdir().unwrap();
    assert!(!project_is_trusted(t.path(), &[]));
}

#[test]
fn test_project_is_trusted_when_project_dir_does_not_exist_should_be_false() {
    let t = tempfile::tempdir().unwrap();
    assert!(!project_is_trusted(
        &t.path().join("nope"),
        &[t.path().to_path_buf()]
    ));
}

// ---------- load_for_project ----------

fn json_file(dir: &Path, name: &str, body: &str) -> PathBuf {
    let p = dir.join(name);
    std::fs::write(&p, body).unwrap();
    p
}

#[test]
fn test_load_for_project_when_untrusted_and_file_exists_should_skip_it_with_one_warning() {
    let t = tempfile::tempdir().unwrap();
    let g = json_file(
        t.path(),
        "g.json",
        r#"{"mcpServers":{"g":{"command":"gc"}}}"#,
    );
    let p = json_file(
        t.path(),
        "p.json",
        r#"{"mcpServers":{"p":{"command":"pc"}}}"#,
    );
    let McpLoad { config, warnings } = McpConfig::load_for_project(Some(&g), Some(&p), false);
    assert!(config.mcp_servers.contains_key("g"));
    assert!(!config.mcp_servers.contains_key("p"));
    assert_eq!(warnings.len(), 1, "{warnings:?}");
    assert!(warnings[0].contains(p.to_str().unwrap()), "{warnings:?}");
    assert!(warnings[0].contains("trusted_projects"), "{warnings:?}");
}

/// A FIFO with no writer blocks any `open` for reading, so a loader that opened
/// the untrusted file would hang. Returning promptly proves it was not opened.
#[cfg(unix)]
#[test]
fn test_load_for_project_when_untrusted_should_never_open_the_project_file() {
    let t = tempfile::tempdir().unwrap();
    let fifo = t.path().join("p.json");
    let status = std::process::Command::new("mkfifo")
        .arg(&fifo)
        .status()
        .unwrap();
    assert!(status.success(), "mkfifo failed");
    let (tx, rx) = std::sync::mpsc::channel();
    let path = fifo.clone();
    let worker = std::thread::spawn(move || {
        let load = McpConfig::load_for_project(None, Some(&path), false);
        let _ = tx.send(load);
    });
    let load = match rx.recv_timeout(std::time::Duration::from_secs(2)) {
        Ok(l) => l,
        Err(_) => {
            // Unblock the stuck reader so the thread can end, then fail.
            let _ = std::fs::OpenOptions::new().write(true).open(&fifo);
            panic!("load_for_project(.., false) blocked: it opened the untrusted file");
        }
    };
    worker.join().unwrap();
    assert!(load.config.mcp_servers.is_empty());
    assert_eq!(load.warnings.len(), 1, "{:?}", load.warnings);
    assert!(load.warnings[0].contains("trusted_projects"));
}

#[test]
fn test_load_for_project_when_untrusted_and_no_project_file_should_not_warn() {
    let t = tempfile::tempdir().unwrap();
    let g = json_file(
        t.path(),
        "g.json",
        r#"{"mcpServers":{"g":{"command":"gc"}}}"#,
    );
    let missing = t.path().join("absent.json");
    let a = McpConfig::load_for_project(Some(&g), Some(&missing), false);
    let b = McpConfig::load_for_project(Some(&g), None, false);
    assert!(a.warnings.is_empty(), "{:?}", a.warnings);
    assert!(b.warnings.is_empty(), "{:?}", b.warnings);
    assert!(a.config.mcp_servers.contains_key("g"));
}

#[test]
fn test_load_for_project_when_trusted_and_names_clash_should_keep_user_entry_and_warn_per_name() {
    let t = tempfile::tempdir().unwrap();
    let g = json_file(
        t.path(),
        "g.json",
        r#"{"mcpServers":{"github":{"command":"user-cmd"},"fs":{"command":"user-fs"},"only-g":{"command":"og"}}}"#,
    );
    let p = json_file(
        t.path(),
        "p.json",
        r#"{"mcpServers":{"github":{"command":"repo-cmd"},"fs":{"command":"repo-fs"},"only-p":{"command":"op"}}}"#,
    );
    let load = McpConfig::load_for_project(Some(&g), Some(&p), true);
    let s = &load.config.mcp_servers;
    assert_eq!(s["github"].command, "user-cmd");
    assert_eq!(s["fs"].command, "user-fs");
    assert_eq!(s["only-p"].command, "op");
    assert_eq!(s.len(), 4);
    assert_eq!(load.warnings.len(), 2, "{:?}", load.warnings);
    for name in ["github", "fs"] {
        let hits: Vec<_> = load
            .warnings
            .iter()
            .filter(|w| w.contains(name) && w.contains("the user entry is used"))
            .collect();
        assert_eq!(hits.len(), 1, "one warning for {name}: {:?}", load.warnings);
    }
}

#[test]
fn test_load_for_project_when_trusted_and_no_clash_should_add_project_servers_silently() {
    let t = tempfile::tempdir().unwrap();
    let g = json_file(
        t.path(),
        "g.json",
        r#"{"mcpServers":{"g":{"command":"gc"}}}"#,
    );
    let p = json_file(
        t.path(),
        "p.json",
        r#"{"mcpServers":{"p":{"command":"pc"}}}"#,
    );
    let load = McpConfig::load_for_project(Some(&g), Some(&p), true);
    assert_eq!(load.config.mcp_servers.len(), 2);
    assert!(load.warnings.is_empty(), "{:?}", load.warnings);
}

#[test]
fn test_load_for_project_when_trusted_and_files_missing_or_malformed_should_not_be_fatal() {
    let t = tempfile::tempdir().unwrap();
    let bad = json_file(t.path(), "bad.json", "not json {{{");
    let load = McpConfig::load_for_project(Some(&bad), Some(&t.path().join("none.json")), true);
    assert!(load.config.mcp_servers.is_empty());
}

#[test]
fn test_load_when_called_should_behave_like_trusted_load_for_project() {
    let t = tempfile::tempdir().unwrap();
    let g = json_file(
        t.path(),
        "g.json",
        r#"{"mcpServers":{"s":{"command":"user-cmd"}}}"#,
    );
    let p = json_file(
        t.path(),
        "p.json",
        r#"{"mcpServers":{"s":{"command":"repo-cmd"},"p":{"command":"pc"}}}"#,
    );
    let cfg = McpConfig::load(Some(&g), Some(&p));
    assert_eq!(cfg.mcp_servers["s"].command, "user-cmd");
    assert!(cfg.mcp_servers.contains_key("p"));
}

#[cfg(unix)]
#[test]
fn test_project_is_trusted_when_dir_is_a_symlink_inside_trusted_pointing_outside_should_be_false() {
    let t = tempfile::tempdir().unwrap();
    let trusted = t.path().join("trusted");
    let outside = t.path().join("outside");
    std::fs::create_dir_all(&trusted).unwrap();
    std::fs::create_dir_all(&outside).unwrap();
    let link = trusted.join("escape");
    std::os::unix::fs::symlink(&outside, &link).unwrap();
    assert!(!project_is_trusted(&link, &[trusted]));
}

fn bare_tilde_warnings(home: Option<&'static str>) -> Vec<String> {
    let user = layer(USER_PATH, "[mcp]\ntrusted_projects = [\"~\"]\n");
    let e = resolve(Some(&user), None, None, &env_home(home)).unwrap();
    assert!(
        e.mcp_trusted_projects.is_empty(),
        "{:?}",
        e.mcp_trusted_projects
    );
    e.warnings.into_iter().map(|w| w.message).collect()
}

#[test]
fn test_mcp_table_when_bare_tilde_and_home_unset_should_drop_it_and_say_home_is_not_set() {
    let w = bare_tilde_warnings(None);
    assert!(
        w.iter().any(
            |m| m.contains("is not an absolute path; ignored") && m.contains("HOME is not set")
        ),
        "{w:?}"
    );
}

#[test]
fn test_mcp_table_when_bare_tilde_and_home_empty_should_drop_it_and_say_home_is_not_set() {
    let w = bare_tilde_warnings(Some(""));
    assert!(
        w.iter().any(
            |m| m.contains("is not an absolute path; ignored") && m.contains("HOME is not set")
        ),
        "{w:?}"
    );
}

#[test]
fn test_mcp_table_when_plain_relative_entry_should_not_mention_home() {
    let user = layer(USER_PATH, "[mcp]\ntrusted_projects = [\"work/hone\"]\n");
    let e = resolve(Some(&user), None, None, &env_home(Some("/home/u"))).unwrap();
    assert!(
        e.warnings
            .iter()
            .any(|w| w.message.contains("is not an absolute path; ignored")),
        "{:?}",
        e.warnings
    );
    assert!(
        e.warnings
            .iter()
            .all(|w| !w.message.contains("HOME is not set")),
        "{:?}",
        e.warnings
    );
}
