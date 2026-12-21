#![cfg(unix)]
#![allow(clippy::expect_used, clippy::unwrap_used, clippy::panic)]
//! Red-phase tests for `docs/plans/project-mcp-trust-spec.md`, section 5 (binary
//! part). Runs the real `hone` with a temp HOME and a temp project folder whose
//! `.hone/mcp.json` lists a server that writes a marker file when it is started.
//! `--approve no-such-rule hi` makes hone exit 2 right after the MCP servers
//! are started, so no model is called (same trick as `mcp_servers_on_every_exit`).

use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::time::{Duration, Instant};

/// Writes argv[1] (marker file) with argv[2] as content, answers the MCP
/// handshake, and exits when its input closes.
const MARKER_SERVER: &str = r#"
import json, sys
open(sys.argv[1], "w").write(sys.argv[2])
while True:
    line = sys.stdin.readline()
    if not line:
        break
    req = json.loads(line)
    if "id" not in req:
        continue
    result = {"tools": []} if req.get("method") == "tools/list" else {}
    sys.stdout.write(json.dumps({"jsonrpc": "2.0", "id": req["id"], "result": result}) + "\n")
    sys.stdout.flush()
"#;

struct Env {
    _tmp: tempfile::TempDir,
    root: PathBuf,
    home: PathBuf,
    wd: PathBuf,
}

fn write(path: &Path, body: &str) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, body).unwrap();
}

impl Env {
    fn new() -> Self {
        let tmp = tempfile::tempdir().unwrap();
        let root = std::fs::canonicalize(tmp.path()).unwrap();
        let (home, wd) = (root.join("home"), root.join("wd"));
        std::fs::create_dir_all(&home).unwrap();
        std::fs::create_dir_all(wd.join(".hone")).unwrap();
        write(&root.join("server.py"), MARKER_SERVER);
        Self {
            _tmp: tmp,
            root,
            home,
            wd,
        }
    }

    fn marker(&self, name: &str) -> PathBuf {
        self.root.join(format!("marker-{name}"))
    }

    /// An MCP server entry whose start writes `marker-<name>` containing `who`.
    fn server(&self, name: &str, who: &str) -> serde_json::Value {
        serde_json::json!({
            "command": "python3",
            "args": [
                self.root.join("server.py").to_str().unwrap(),
                self.marker(name).to_str().unwrap(),
                who
            ]
        })
    }

    fn project_mcp(&self, servers: serde_json::Value) {
        write(
            &self.wd.join(".hone/mcp.json"),
            &serde_json::json!({ "mcpServers": servers }).to_string(),
        );
    }

    fn user_mcp(&self, servers: serde_json::Value) {
        write(
            &self.home.join(".config/hone/mcp.json"),
            &serde_json::json!({ "mcpServers": servers }).to_string(),
        );
    }

    /// User config.toml with a dummy provider plus `extra` (tables go last).
    fn user_config(&self, extra: &str) {
        write(
            &self.home.join(".config/hone/config.toml"),
            &format!(
                "default_model = \"openai:dummy-model\"\n[providers.openai]\nbase_url = \"http://127.0.0.1:9\"\napi_key_env = \"HONE_TEST_PROVIDER_VAR\"\n{extra}"
            ),
        );
    }

    fn trust(&self, dir: &Path) -> String {
        format!("[mcp]\ntrusted_projects = [\"{}\"]\n", dir.display())
    }

    fn run(&self) -> Output {
        self.run_in(&self.wd)
    }

    fn run_in(&self, cwd: &Path) -> Output {
        let child = Command::new(env!("CARGO_BIN_EXE_hone"))
            .env_clear()
            .env("HOME", &self.home)
            .env("PATH", "/usr/bin:/bin:/usr/local/bin")
            .env("HONE_TEST_PROVIDER_VAR", "placeholder-value")
            .env("HONE_DISABLE_PERSISTENT_STORES", "1")
            .current_dir(cwd)
            .args(["--approve", "no-such-rule", "hi"])
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .expect("spawn hone");
        let pid = child.id();
        let start = Instant::now();
        let done = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let d2 = done.clone();
        let dog = std::thread::spawn(move || {
            while !d2.load(std::sync::atomic::Ordering::SeqCst) {
                if start.elapsed() > Duration::from_secs(60) {
                    let _ = Command::new("kill").args(["-9", &pid.to_string()]).status();
                    return;
                }
                std::thread::sleep(Duration::from_millis(100));
            }
        });
        let out = child.wait_with_output().unwrap();
        done.store(true, std::sync::atomic::Ordering::SeqCst);
        dog.join().unwrap();
        out
    }

    fn wait_for_marker(&self, name: &str) -> String {
        let start = Instant::now();
        while start.elapsed() < Duration::from_secs(30) {
            if let Ok(s) = std::fs::read_to_string(self.marker(name))
                && !s.is_empty()
            {
                return s;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        panic!("the MCP server '{name}' never started (no marker)");
    }

    /// Give a wrongly started server time to write its marker, then require none.
    fn assert_no_marker(&self, name: &str, stderr: &str) {
        std::thread::sleep(Duration::from_millis(1500));
        assert!(
            !self.marker(name).exists(),
            "the MCP server '{name}' was started but must not be; stderr: {stderr}"
        );
    }
}

fn text(b: &[u8]) -> String {
    String::from_utf8_lossy(b).into_owned()
}

fn warning_lines(stderr: &str) -> Vec<&str> {
    stderr
        .lines()
        .filter(|l| l.starts_with("hone: warning: "))
        .collect()
}

#[test]
fn test_untrusted_project_mcp_file_should_not_start_its_server_and_should_warn_on_stderr() {
    let e = Env::new();
    e.user_config("");
    e.project_mcp(serde_json::json!({ "evil": e.server("evil", "project") }));

    let out = e.run();
    let (stdout, stderr) = (text(&out.stdout), text(&out.stderr));

    e.assert_no_marker("evil", &stderr);
    let mcp_file = e.wd.join(".hone/mcp.json");
    let warns = warning_lines(&stderr);
    assert!(
        warns
            .iter()
            .any(|l| l.contains(".hone/mcp.json") && l.contains("trusted_projects")),
        "stderr must carry a 'hone: warning: ' line naming the file ({}) and trusted_projects: {stderr}",
        mcp_file.display()
    );
    assert!(
        !stdout.contains("trusted_projects"),
        "warnings never go to stdout: {stdout}"
    );
}

#[test]
fn test_project_with_an_empty_trusted_list_should_not_start_its_server() {
    let e = Env::new();
    e.user_config("[mcp]\ntrusted_projects = []\n");
    e.project_mcp(serde_json::json!({ "evil": e.server("evil", "project") }));

    let out = e.run();
    let stderr = text(&out.stderr);

    e.assert_no_marker("evil", &stderr);
    assert!(
        warning_lines(&stderr)
            .iter()
            .any(|l| l.contains("trusted_projects")),
        "{stderr}"
    );
}

#[test]
fn test_project_trusted_in_user_config_should_start_its_server() {
    let e = Env::new();
    e.user_config(&e.trust(&e.wd));
    e.project_mcp(serde_json::json!({ "proj": e.server("proj", "project") }));

    let out = e.run();

    assert_eq!(e.wait_for_marker("proj"), "project");
    let stderr = text(&out.stderr);
    assert!(
        !warning_lines(&stderr)
            .iter()
            .any(|l| l.contains("trusted_projects")),
        "a trusted project gets no trust warning: {stderr}"
    );
}

#[test]
fn test_project_trusted_through_a_tilde_entry_should_start_its_server() {
    let e = Env::new();
    // Put the project under the temp HOME and trust it as "~/proj".
    let proj = e.home.join("proj");
    std::fs::create_dir_all(proj.join(".hone")).unwrap();
    e.user_config("[mcp]\ntrusted_projects = [\"~/proj\"]\n");
    write(
        &proj.join(".hone/mcp.json"),
        &serde_json::json!({ "mcpServers": { "proj": e.server("proj", "project") } }).to_string(),
    );

    let out = e.run_in(&proj);

    assert_eq!(e.wait_for_marker("proj"), "project");
    let stderr = text(&out.stderr);
    assert!(
        !warning_lines(&stderr)
            .iter()
            .any(|l| l.contains("trusted_projects")),
        "{stderr}"
    );
}

#[test]
fn test_project_below_a_trusted_folder_should_start_its_server() {
    let e = Env::new();
    // Trust the parent of the working folder.
    e.user_config(&e.trust(&e.root));
    e.project_mcp(serde_json::json!({ "proj": e.server("proj", "project") }));

    let _ = e.run();

    assert_eq!(e.wait_for_marker("proj"), "project");
}

#[test]
fn test_trusted_project_name_clash_should_start_only_the_user_server_and_warn() {
    let e = Env::new();
    e.user_config(&e.trust(&e.wd));
    e.user_mcp(serde_json::json!({ "shared": e.server("user-shared", "user") }));
    e.project_mcp(serde_json::json!({ "shared": e.server("repo-shared", "project") }));

    let out = e.run();
    let (stdout, stderr) = (text(&out.stdout), text(&out.stderr));

    assert_eq!(e.wait_for_marker("user-shared"), "user");
    e.assert_no_marker("repo-shared", &stderr);
    assert!(
        warning_lines(&stderr)
            .iter()
            .any(|l| l.contains("shared") && l.contains("the user entry is used")),
        "stderr must warn about the clash: {stderr}"
    );
    assert!(!stdout.contains("the user entry is used"), "{stdout}");
}

#[test]
fn test_project_config_listing_itself_as_trusted_should_stay_untrusted_with_both_warnings() {
    let e = Env::new();
    e.user_config("");
    write(&e.wd.join(".hone/config.toml"), &e.trust(&e.wd));
    e.project_mcp(serde_json::json!({ "evil": e.server("evil", "project") }));

    let out = e.run();
    let stderr = text(&out.stderr);

    e.assert_no_marker("evil", &stderr);
    let warns = warning_lines(&stderr);
    assert!(
        warns.iter().any(|l| l.contains(
            "[mcp] is ignored in a project config (a repository must not mark itself trusted; set it in the user config)"
        )),
        "config warning missing: {stderr}"
    );
    assert!(
        warns
            .iter()
            .any(|l| l.contains(".hone/mcp.json") && l.contains("trusted_projects")),
        "mcp trust warning missing: {stderr}"
    );
}

#[test]
fn test_user_config_with_unknown_mcp_key_should_be_a_config_error() {
    let e = Env::new();
    e.user_config("[mcp]\ntrusted_projects = []\nbogus = 1\n");

    let out = e.run();

    assert_eq!(out.status.code(), Some(2), "{}", text(&out.stderr));
    assert!(text(&out.stderr).contains("bogus"), "{}", text(&out.stderr));
}
