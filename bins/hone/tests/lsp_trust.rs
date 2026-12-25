#![cfg(unix)]
#![allow(clippy::expect_used, clippy::unwrap_used, clippy::panic)]
//! Red-phase tests for `docs/plans/lsp-trust-spec.md`, section 3 (binary part). Runs the
//! real `hone` with a temp HOME and a working folder holding a manifest, with fake
//! language servers (shell scripts that write a marker file and exit) first on `PATH`.
//! `--approve no-such-rule hi` makes hone exit 2 right after start-up, so no model is
//! called (same trick as `project_mcp_trust.rs`). The fake server exits at once, so the
//! bridge's handshake fails and hone falls back to the mock bridge.

use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::time::{Duration, Instant};

/// (manifest file, server command) for each language the spec lists.
const LANGS: [(&str, &str); 4] = [
    ("Cargo.toml", "rust-analyzer"),
    ("package.json", "typescript-language-server"),
    ("go.mod", "gopls"),
    ("pyproject.toml", "pyright-langserver"),
];

struct Env {
    _tmp: tempfile::TempDir,
    root: PathBuf,
    home: PathBuf,
    wd: PathBuf,
    bin: PathBuf,
}

fn write(path: &Path, body: &str) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, body).unwrap();
}

impl Env {
    fn new() -> Self {
        let tmp = tempfile::tempdir().unwrap();
        let root = std::fs::canonicalize(tmp.path()).unwrap();
        let (home, wd, bin) = (root.join("home"), root.join("wd"), root.join("bin"));
        std::fs::create_dir_all(&home).unwrap();
        std::fs::create_dir_all(wd.join(".hone")).unwrap();
        std::fs::create_dir_all(&bin).unwrap();
        Self {
            _tmp: tmp,
            root,
            home,
            wd,
            bin,
        }
    }

    fn marker(&self, command: &str) -> PathBuf {
        self.root.join(format!("marker-{command}"))
    }

    /// A fake server `command` in the temp bin folder: it records that it ran, then exits.
    fn install_fake(&self, command: &str) {
        let script = format!(
            "#!/bin/sh\necho \"$0 $*\" > '{}'\nexit 0\n",
            self.marker(command).display()
        );
        let p = self.bin.join(command);
        std::fs::write(&p, script).unwrap();
        std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).unwrap();
    }

    fn install_all_fakes(&self) {
        for (_, c) in LANGS {
            self.install_fake(c);
        }
    }

    fn manifest(&self, dir: &Path, file: &str) {
        let body = match file {
            "Cargo.toml" => "[package]\nname = \"x\"\nversion = \"0.1.0\"\n",
            "package.json" => "{\"name\":\"x\"}\n",
            "go.mod" => "module x\n\ngo 1.22\n",
            _ => "[project]\nname = \"x\"\n",
        };
        write(&dir.join(file), body);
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

    /// Run hone in `cwd` with the fake bin folder first on PATH (`with_fakes`) or not at all.
    fn run_in(&self, cwd: &Path, with_fakes: bool) -> (Output, Duration) {
        let path = if with_fakes {
            format!("{}:/usr/bin:/bin", self.bin.display())
        } else {
            "/usr/bin:/bin".to_owned()
        };
        let start = Instant::now();
        let child = Command::new(env!("CARGO_BIN_EXE_hone"))
            .env_clear()
            .env("HOME", &self.home)
            .env("PATH", path)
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
        (out, start.elapsed())
    }

    fn wait_for_marker(&self, command: &str) {
        let start = Instant::now();
        while start.elapsed() < Duration::from_secs(30) {
            if self.marker(command).exists() {
                return;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        panic!("the language server '{command}' was never started (no marker)");
    }

    fn assert_no_marker(&self, command: &str, stderr: &str) {
        std::thread::sleep(Duration::from_millis(1500));
        assert!(
            !self.marker(command).exists(),
            "'{command}' was started but must not be; stderr: {stderr}"
        );
    }
}

fn text(b: &[u8]) -> String {
    String::from_utf8_lossy(b).into_owned()
}

/// The lines of stderr that are the language-server trust warning.
fn lsp_warnings(stderr: &str) -> Vec<&str> {
    stderr
        .lines()
        .filter(|l| l.starts_with("hone: warning: not starting "))
        .collect()
}

fn expected_warning(command: &str, folder: &Path) -> String {
    format!(
        "hone: warning: not starting {command}: this folder is not trusted; add {} to [mcp] trusted_projects in the user config.toml to turn on language-server tools",
        folder.display()
    )
}

/// True when a real server for `command` sits on the PATH the no-fakes runs use.
fn real_server_on_base_path(command: &str) -> bool {
    ["/usr/bin", "/bin"]
        .iter()
        .any(|d| Path::new(d).join(command).exists())
}

#[test]
fn test_untrusted_rust_folder_should_not_start_rust_analyzer_and_warn_exactly_once() {
    let e = Env::new();
    e.user_config("");
    e.manifest(&e.wd, "Cargo.toml");
    e.install_all_fakes();

    let (out, _) = e.run_in(&e.wd, true);
    let (stdout, stderr) = (text(&out.stdout), text(&out.stderr));

    e.assert_no_marker("rust-analyzer", &stderr);
    let warns = lsp_warnings(&stderr);
    assert_eq!(
        warns,
        vec![expected_warning("rust-analyzer", &e.wd)],
        "{stderr}"
    );
    assert!(
        !stdout.contains("not starting"),
        "warnings never go to stdout: {stdout}"
    );
}

#[test]
fn test_untrusted_folder_should_still_start_hone_promptly() {
    let e = Env::new();
    e.user_config("");
    e.manifest(&e.wd, "Cargo.toml");
    e.install_all_fakes();

    let (out, took) = e.run_in(&e.wd, true);

    assert_eq!(out.status.code(), Some(2), "{}", text(&out.stderr));
    assert!(took < Duration::from_secs(30), "took {took:?}");
}

#[test]
fn test_untrusted_folders_of_every_language_should_start_no_server() {
    for (manifest, command) in LANGS {
        let e = Env::new();
        e.user_config("");
        e.manifest(&e.wd, manifest);
        e.install_all_fakes();

        let (out, _) = e.run_in(&e.wd, true);
        let stderr = text(&out.stderr);

        e.assert_no_marker(command, &stderr);
        assert_eq!(
            lsp_warnings(&stderr),
            vec![expected_warning(command, &e.wd)],
            "{manifest}: {stderr}"
        );
    }
}

#[test]
fn test_requirements_txt_folder_is_a_python_folder_and_is_gated_too() {
    let e = Env::new();
    e.user_config("");
    write(&e.wd.join("requirements.txt"), "requests\n");
    e.install_all_fakes();

    let (out, _) = e.run_in(&e.wd, true);
    let stderr = text(&out.stderr);

    e.assert_no_marker("pyright-langserver", &stderr);
    assert_eq!(
        lsp_warnings(&stderr),
        vec![expected_warning("pyright-langserver", &e.wd)],
        "{stderr}"
    );
}

#[test]
fn test_trusted_folder_of_every_language_should_start_its_server_without_a_warning() {
    for (manifest, command) in LANGS {
        let e = Env::new();
        e.user_config(&e.trust(&e.wd));
        e.manifest(&e.wd, manifest);
        e.install_all_fakes();

        let (out, took) = e.run_in(&e.wd, true);
        let stderr = text(&out.stderr);

        e.wait_for_marker(command);
        assert!(lsp_warnings(&stderr).is_empty(), "{manifest}: {stderr}");
        assert_eq!(out.status.code(), Some(2), "{manifest}: {stderr}");
        assert!(took < Duration::from_secs(30), "{manifest}: took {took:?}");
    }
}

#[test]
fn test_folder_below_a_trusted_folder_should_start_its_server() {
    let e = Env::new();
    e.user_config(&e.trust(&e.root));
    e.manifest(&e.wd, "Cargo.toml");
    e.install_all_fakes();

    let (out, _) = e.run_in(&e.wd, true);

    e.wait_for_marker("rust-analyzer");
    assert!(
        lsp_warnings(&text(&out.stderr)).is_empty(),
        "{}",
        text(&out.stderr)
    );
}

#[test]
fn test_folder_trusted_through_a_tilde_entry_should_start_its_server() {
    let e = Env::new();
    let proj = e.home.join("proj");
    std::fs::create_dir_all(&proj).unwrap();
    e.user_config("[mcp]\ntrusted_projects = [\"~/proj\"]\n");
    e.manifest(&proj, "Cargo.toml");
    e.install_all_fakes();

    let (out, _) = e.run_in(&proj, true);

    e.wait_for_marker("rust-analyzer");
    assert!(
        lsp_warnings(&text(&out.stderr)).is_empty(),
        "{}",
        text(&out.stderr)
    );
}

#[test]
fn test_a_sibling_of_a_trusted_folder_is_not_trusted() {
    let e = Env::new();
    let trusted = e.root.join("trusted");
    std::fs::create_dir_all(&trusted).unwrap();
    e.user_config(&e.trust(&trusted));
    e.manifest(&e.wd, "Cargo.toml");
    e.install_all_fakes();

    let (out, _) = e.run_in(&e.wd, true);
    let stderr = text(&out.stderr);

    e.assert_no_marker("rust-analyzer", &stderr);
    assert_eq!(lsp_warnings(&stderr).len(), 1, "{stderr}");
}

#[test]
fn test_untrusted_folder_without_a_server_on_path_should_not_warn() {
    if real_server_on_base_path("rust-analyzer") {
        eprintln!("skipped: a real rust-analyzer is in /usr/bin or /bin");
        return;
    }
    let e = Env::new();
    e.user_config("");
    e.manifest(&e.wd, "Cargo.toml");
    // The fakes exist but their folder is not on PATH.
    e.install_all_fakes();

    let (out, _) = e.run_in(&e.wd, false);
    let stderr = text(&out.stderr);

    e.assert_no_marker("rust-analyzer", &stderr);
    assert!(lsp_warnings(&stderr).is_empty(), "{stderr}");
    assert_eq!(out.status.code(), Some(2), "{stderr}");
}

#[test]
fn test_only_a_non_executable_file_on_path_should_not_warn() {
    if real_server_on_base_path("rust-analyzer") {
        eprintln!("skipped: a real rust-analyzer is in /usr/bin or /bin");
        return;
    }
    let e = Env::new();
    e.user_config("");
    e.manifest(&e.wd, "Cargo.toml");
    let p = e.bin.join("rust-analyzer");
    std::fs::write(&p, "#!/bin/sh\n").unwrap();
    std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o644)).unwrap();

    let (out, _) = e.run_in(&e.wd, true);

    assert!(
        lsp_warnings(&text(&out.stderr)).is_empty(),
        "{}",
        text(&out.stderr)
    );
}

#[test]
fn test_folder_without_a_manifest_should_start_no_server_and_not_warn() {
    let e = Env::new();
    e.user_config("");
    e.install_all_fakes();

    let (out, _) = e.run_in(&e.wd, true);
    let stderr = text(&out.stderr);

    for (_, command) in LANGS {
        e.assert_no_marker(command, &stderr);
    }
    assert!(lsp_warnings(&stderr).is_empty(), "{stderr}");
}

#[test]
fn test_trusted_folder_without_a_manifest_should_start_no_server() {
    let e = Env::new();
    e.user_config(&e.trust(&e.wd));
    e.install_all_fakes();

    let (out, _) = e.run_in(&e.wd, true);
    let stderr = text(&out.stderr);

    for (_, command) in LANGS {
        e.assert_no_marker(command, &stderr);
    }
    assert!(lsp_warnings(&stderr).is_empty(), "{stderr}");
}

#[test]
fn test_project_config_listing_its_own_folder_should_stay_untrusted() {
    let e = Env::new();
    e.user_config("");
    write(&e.wd.join(".hone/config.toml"), &e.trust(&e.wd));
    e.manifest(&e.wd, "Cargo.toml");
    e.install_all_fakes();

    let (out, _) = e.run_in(&e.wd, true);
    let stderr = text(&out.stderr);

    e.assert_no_marker("rust-analyzer", &stderr);
    assert_eq!(
        lsp_warnings(&stderr),
        vec![expected_warning("rust-analyzer", &e.wd)],
        "{stderr}"
    );
}

// ---------------------------------------------------------------------------
// What the model gets (review fix): a fake OpenAI-compatible server asks for
// `lsp_diagnostics`, then answers; the test reads the tool message in the second request.
// ---------------------------------------------------------------------------

mod model_view {
    use super::*;
    use std::io::{Read, Write};
    use std::net::TcpListener;
    use std::sync::{Arc, Mutex};

    /// Scripted OpenAI-compatible chat server: request 0 gets a tool call, later ones a text.
    pub struct Mock {
        pub url: String,
        pub seen: Arc<Mutex<Vec<serde_json::Value>>>,
    }

    fn sse(v: serde_json::Value) -> String {
        format!("data: {v}\n\n")
    }

    fn tool_call_body(file: &str) -> String {
        let args = serde_json::json!({ "file": file }).to_string();
        let first = sse(
            serde_json::json!({"choices":[{"index":0,"delta":{"tool_calls":[
            {"index":0,"id":"call_lsp_1","type":"function",
             "function":{"name":"lsp_diagnostics","arguments":args}}]},"finish_reason":null}]}),
        );
        let fin = sse(serde_json::json!({"choices":[{"index":0,"delta":{},
            "finish_reason":"tool_calls"}],"usage":{"prompt_tokens":3,"completion_tokens":2}}));
        format!("{first}{fin}data: [DONE]\n\n")
    }

    fn answer_body() -> String {
        let text = sse(serde_json::json!({"choices":[{"index":0,
            "delta":{"content":"all done"},"finish_reason":null}]}));
        let fin = sse(serde_json::json!({"choices":[{"index":0,"delta":{},
            "finish_reason":"stop"}],"usage":{"prompt_tokens":3,"completion_tokens":2}}));
        format!("{text}{fin}data: [DONE]\n\n")
    }

    impl Mock {
        pub fn start(file: &'static str) -> Mock {
            let listener = TcpListener::bind("127.0.0.1:0").unwrap();
            let url = format!("http://{}", listener.local_addr().unwrap());
            let seen: Arc<Mutex<Vec<serde_json::Value>>> = Arc::default();
            let s = Arc::clone(&seen);
            std::thread::spawn(move || {
                for stream in listener.incoming() {
                    let Ok(mut stream) = stream else { continue };
                    let s = Arc::clone(&s);
                    std::thread::spawn(move || {
                        stream.set_read_timeout(Some(Duration::from_secs(10))).ok();
                        let mut buf = Vec::new();
                        let mut chunk = [0u8; 4096];
                        let header_end = loop {
                            match stream.read(&mut chunk) {
                                Ok(0) | Err(_) => return,
                                Ok(n) => buf.extend_from_slice(&chunk[..n]),
                            }
                            if let Some(p) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                                break p + 4;
                            }
                        };
                        let head = String::from_utf8_lossy(&buf[..header_end]).to_lowercase();
                        let len = head
                            .lines()
                            .find_map(|l| l.strip_prefix("content-length:"))
                            .and_then(|v| v.trim().parse::<usize>().ok())
                            .unwrap_or(0);
                        while buf.len() < header_end + len {
                            match stream.read(&mut chunk) {
                                Ok(0) | Err(_) => break,
                                Ok(n) => buf.extend_from_slice(&chunk[..n]),
                            }
                        }
                        let body: serde_json::Value =
                            serde_json::from_slice(&buf[header_end..]).unwrap_or_default();
                        // A turn that already carries a tool message gets the final answer.
                        let has_tool = body["messages"]
                            .as_array()
                            .is_some_and(|m| m.iter().any(|x| x["role"] == "tool"));
                        s.lock().unwrap().push(body);
                        let payload = if has_tool {
                            answer_body()
                        } else {
                            tool_call_body(file)
                        };
                        let resp = format!(
                            "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nConnection: close\r\nContent-Length: {}\r\n\r\n{payload}",
                            payload.len()
                        );
                        let _ = stream.write_all(resp.as_bytes());
                        let _ = stream.flush();
                    });
                }
            });
            Mock { url, seen }
        }

        /// The content of the tool message for the `lsp_diagnostics` call, as the model got it.
        pub fn tool_content(&self) -> Option<String> {
            let seen = self.seen.lock().unwrap();
            seen.iter().find_map(|body| {
                body["messages"].as_array()?.iter().find_map(|m| {
                    (m["role"] == "tool").then(|| match &m["content"] {
                        serde_json::Value::String(s) => s.clone(),
                        other => other.to_string(),
                    })
                })
            })
        }
    }
}

impl Env {
    /// User config pointing the dummy OpenAI provider at `base_url`, plus `extra`.
    fn user_config_for(&self, base_url: &str, extra: &str) {
        write(
            &self.home.join(".config/hone/config.toml"),
            &format!(
                "default_model = \"openai:dummy-model\"\n[providers.openai]\nbase_url = \"{base_url}\"\napi_key_env = \"HONE_TEST_PROVIDER_VAR\"\n{extra}"
            ),
        );
    }

    /// A one-shot run that really calls the (fake) model.
    fn run_model(&self, with_fakes: bool) -> (Output, Duration) {
        self.run_model_env(with_fakes, &[])
    }

    /// Like `run_model`, with extra environment variables (the harness uses `env_clear`).
    fn run_model_env(&self, with_fakes: bool, extra: &[(&str, &Path)]) -> (Output, Duration) {
        let path = if with_fakes {
            format!("{}:/usr/bin:/bin", self.bin.display())
        } else {
            "/usr/bin:/bin".to_owned()
        };
        let start = Instant::now();
        let child = Command::new(env!("CARGO_BIN_EXE_hone"))
            .env_clear()
            .env("HOME", &self.home)
            .env("PATH", path)
            .env("HONE_TEST_PROVIDER_VAR", "placeholder-value")
            .env("HONE_DISABLE_PERSISTENT_STORES", "1")
            .envs(extra.iter().map(|(k, v)| (*k, *v)))
            .current_dir(&self.wd)
            .args(["--no-clarify", "--no-inject", "check src/main.rs"])
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .expect("spawn hone");
        let pid = child.id();
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let _ = tx.send(child.wait_with_output());
        });
        match rx.recv_timeout(Duration::from_secs(60)) {
            Ok(Ok(o)) => (o, start.elapsed()),
            _ => {
                let _ = Command::new("kill").args(["-9", &pid.to_string()]).status();
                panic!("hone timed out");
            }
        }
    }

    /// A Rust project with `src/main.rs` and one fake server per language on PATH.
    fn rust_project_with_model(&self, extra_config: &str) -> model_view::Mock {
        let mock = model_view::Mock::start("src/main.rs");
        self.user_config_for(&mock.url, extra_config);
        self.manifest(&self.wd, "Cargo.toml");
        write(&self.wd.join("src/main.rs"), "fn main() {}\n");
        self.install_all_fakes();
        mock
    }
}

fn tool_content_or_dump(mock: &model_view::Mock, out: &Output) -> String {
    mock.tool_content().unwrap_or_else(|| {
        panic!(
            "the model never received a tool result.\nrequests: {:?}\nstdout: {}\nstderr: {}",
            mock.seen.lock().unwrap(),
            text(&out.stdout),
            text(&out.stderr)
        )
    })
}

#[test]
fn test_untrusted_folder_with_the_server_on_path_gives_the_model_an_error_with_the_reason() {
    let e = Env::new();
    let mock = e.rust_project_with_model("");

    let (out, _) = e.run_model(true);
    let content = tool_content_or_dump(&mock, &out);

    assert!(content.contains("language server not started"), "{content}");
    assert!(content.contains("is not trusted"), "{content}");
    e.assert_no_marker("rust-analyzer", &text(&out.stderr));
}

#[test]
fn test_untrusted_folder_without_the_server_on_path_gives_the_model_the_mocks_empty_result() {
    if real_server_on_base_path("rust-analyzer") {
        eprintln!("skipped: a real rust-analyzer is in /usr/bin or /bin");
        return;
    }
    let e = Env::new();
    let mock = e.rust_project_with_model("");

    // The fakes exist but their folder is not on PATH, so no server could have started.
    let (out, _) = e.run_model(false);
    let content = tool_content_or_dump(&mock, &out);

    assert!(!content.contains("not trusted"), "{content}");
    assert!(
        !content.contains("language server not started"),
        "{content}"
    );
    assert!(!content.to_lowercase().contains("error"), "{content}");
    assert!(
        lsp_warnings(&text(&out.stderr)).is_empty(),
        "{}",
        text(&out.stderr)
    );
}

#[test]
fn test_trusted_folder_whose_server_fails_the_handshake_gives_the_model_the_mocks_empty_result() {
    let e = Env::new();
    let wd = e.wd.clone();
    let mock = e.rust_project_with_model(&e.trust(&wd));

    let (out, _) = e.run_model(true);
    let content = tool_content_or_dump(&mock, &out);

    e.wait_for_marker("rust-analyzer");
    assert!(!content.contains("not trusted"), "{content}");
    assert!(
        !content.contains("language server not started"),
        "{content}"
    );
    assert!(!content.to_lowercase().contains("error"), "{content}");
}

// ---------------------------------------------------------------------------
// rustup's proxy (review fix, round 2): a `rust-analyzer` that is a symlink to `rustup` only
// counts when the toolchain really has the component. Nothing may be run to decide.
// ---------------------------------------------------------------------------

impl Env {
    /// A Rust project, a fake `rustup` that writes `marker-rustup` when run, and a
    /// `rust-analyzer` symlink to it as the only server on PATH. `RUSTUP_HOME` is a temp
    /// dir whose one toolchain has `bin/rust-analyzer` only when `component` is true.
    fn rustup_proxy_project(&self, component: bool) -> (model_view::Mock, PathBuf) {
        let mock = model_view::Mock::start("src/main.rs");
        self.user_config_for(&mock.url, "");
        self.manifest(&self.wd, "Cargo.toml");
        write(&self.wd.join("src/main.rs"), "fn main() {}\n");

        let script = format!(
            "#!/bin/sh\necho \"$0 $*\" > '{}'\nexit 0\n",
            self.marker("rustup").display()
        );
        let rustup = self.bin.join("rustup");
        std::fs::write(&rustup, script).unwrap();
        std::fs::set_permissions(&rustup, std::fs::Permissions::from_mode(0o755)).unwrap();
        std::os::unix::fs::symlink(&rustup, self.bin.join("rust-analyzer")).unwrap();

        let rustup_home = self.root.join("rustup-home");
        let tc_bin = rustup_home.join("toolchains/stable-test/bin");
        std::fs::create_dir_all(&tc_bin).unwrap();
        if component {
            let ra = tc_bin.join("rust-analyzer");
            std::fs::write(&ra, "#!/bin/sh\nexit 0\n").unwrap();
            std::fs::set_permissions(&ra, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        (mock, rustup_home)
    }
}

#[test]
fn test_rustup_proxy_without_the_component_should_not_warn_and_the_model_gets_the_mocks_result() {
    let e = Env::new();
    let (mock, rustup_home) = e.rustup_proxy_project(false);

    let (out, _) = e.run_model_env(true, &[("RUSTUP_HOME", &rustup_home)]);
    let stderr = text(&out.stderr);
    let content = tool_content_or_dump(&mock, &out);

    e.assert_no_marker("rustup", &stderr);
    e.assert_no_marker("rust-analyzer", &stderr);
    assert!(
        lsp_warnings(&stderr).is_empty(),
        "a proxy without the component is not a server: {stderr}"
    );
    assert!(!content.contains("not trusted"), "{content}");
    assert!(
        !content.contains("language server not started"),
        "{content}"
    );
    assert!(!content.to_lowercase().contains("error"), "{content}");
}

#[test]
fn test_rustup_proxy_with_the_component_should_warn_once_and_run_nothing() {
    let e = Env::new();
    let (mock, rustup_home) = e.rustup_proxy_project(true);

    let (out, _) = e.run_model_env(true, &[("RUSTUP_HOME", &rustup_home)]);
    let stderr = text(&out.stderr);
    let content = tool_content_or_dump(&mock, &out);

    e.assert_no_marker("rustup", &stderr);
    assert_eq!(
        lsp_warnings(&stderr),
        vec![expected_warning("rust-analyzer", &e.wd)],
        "{stderr}"
    );
    assert!(content.contains("language server not started"), "{content}");
    assert!(content.contains("is not trusted"), "{content}");
}
