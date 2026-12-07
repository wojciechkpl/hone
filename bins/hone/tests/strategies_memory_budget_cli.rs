#![cfg(unix)]
#![allow(clippy::expect_used, clippy::unwrap_used, clippy::panic)]
//! K9 and C3 (through the binary) of `docs/plans/recall-token-budget-2026-12.md`:
//! `hone strategies` shows `max_tokens` among the `memory.recaller` params, with its origin
//! (`--json`: `params.max_tokens` and `param_origins.max_tokens`; text: the params line and a
//! `max_tokens chosen by: <origin>` line inside the `memory.recaller` block), and an
//! out-of-range `[memory] max_tokens` makes `--check` exit 2 naming the file and the key.

use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

use serde_json::Value;

struct Env {
    _tmp: tempfile::TempDir,
    home: PathBuf,
    project: PathBuf,
}

impl Env {
    fn new() -> Self {
        let tmp = tempfile::tempdir().unwrap();
        let root = std::fs::canonicalize(tmp.path()).unwrap();
        let (home, project) = (root.join("home"), root.join("project"));
        std::fs::create_dir_all(home.join(".config/hone")).unwrap();
        std::fs::create_dir_all(project.join(".hone")).unwrap();
        let e = Self {
            _tmp: tmp,
            home,
            project,
        };
        e.user_config("");
        e
    }

    fn user_config(&self, raw: &str) -> PathBuf {
        let p = self.home.join(".config/hone/config.toml");
        let guard = "[providers.ollama]\nbase_url = \"http://127.0.0.1:9\"\n\n";
        std::fs::write(&p, format!("{guard}{raw}")).unwrap();
        p
    }

    fn project_config(&self, raw: &str) -> PathBuf {
        let p = self.project.join(".hone/config.toml");
        std::fs::write(&p, raw).unwrap();
        p
    }

    fn run(&self, args: &[&str]) -> Output {
        Command::new(env!("CARGO_BIN_EXE_hone"))
            .args(args)
            .env_clear()
            .env("HOME", &self.home)
            .env("PATH", "/usr/bin:/bin")
            .current_dir(&self.project)
            .stdin(Stdio::null())
            .output()
            .unwrap()
    }

    fn json(&self) -> Value {
        let out = self.run(&["strategies", "--json"]);
        assert_eq!(
            out.status.code(),
            Some(0),
            "stderr: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        serde_json::from_slice(&out.stdout).unwrap_or_else(|e| panic!("not JSON: {e}"))
    }
}

fn recaller(v: &Value) -> &Value {
    v["slots"]
        .as_array()
        .unwrap()
        .iter()
        .find(|s| s["slot"] == "memory.recaller")
        .expect("a memory.recaller slot")
}

fn file(p: &Path) -> String {
    format!("file:{}", p.display())
}

#[test]
fn test_k9_json_should_show_the_default_max_tokens_and_its_origin() {
    let v = Env::new().json();
    let r = recaller(&v);
    assert_eq!(r["params"]["max_tokens"], 2000);
    assert_eq!(r["param_origins"]["max_tokens"], "default");
    // the existing params are still there
    assert_eq!(r["params"]["top_k"], 5);
}

#[test]
fn test_k9_json_should_show_a_user_value_with_the_user_file_as_origin() {
    let e = Env::new();
    let user = e.user_config("[memory]\nmax_tokens = 1500\n");
    let v = e.json();
    assert_eq!(recaller(&v)["params"]["max_tokens"], 1500);
    assert_eq!(recaller(&v)["param_origins"]["max_tokens"], file(&user));
}

#[test]
fn test_k9_json_should_show_a_lower_project_value_with_the_project_file_as_origin() {
    let e = Env::new();
    e.user_config("[memory]\nmax_tokens = 3000\n");
    let project = e.project_config("[memory]\nmax_tokens = 800\n");
    let v = e.json();
    assert_eq!(recaller(&v)["params"]["max_tokens"], 800);
    assert_eq!(recaller(&v)["param_origins"]["max_tokens"], file(&project));
    assert_eq!(v["warnings"], serde_json::json!([]));
}

#[test]
fn test_k9_json_should_ignore_a_higher_project_value_with_the_warning() {
    let e = Env::new();
    let user = e.user_config("[memory]\nmax_tokens = 3000\n");
    let project = e.project_config("[memory]\nmax_tokens = 9000\n");
    let v = e.json();
    assert_eq!(recaller(&v)["params"]["max_tokens"], 3000);
    assert_eq!(recaller(&v)["param_origins"]["max_tokens"], file(&user));
    let w = v["warnings"].as_array().unwrap();
    assert_eq!(w.len(), 1, "{w:?}");
    assert_eq!(w[0]["path"], project.display().to_string());
    assert_eq!(
        w[0]["message"],
        "memory.max_tokens = 9000 is higher than the current limit; ignored (a project file can only lower it)"
    );
}

#[test]
fn test_k9_text_should_show_max_tokens_and_its_origin_in_the_recaller_block() {
    let e = Env::new();
    let user = e.user_config("[memory]\nmax_tokens = 1500\n");
    let out = e.run(&["strategies"]);
    assert_eq!(
        out.status.code(),
        Some(0),
        "stderr: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let s = String::from_utf8_lossy(&out.stdout).into_owned();

    let block = s
        .split("\n\n")
        .find(|b| b.starts_with("memory.recaller"))
        .unwrap_or_else(|| panic!("no memory.recaller block:\n{s}"));
    assert!(
        block.contains("\"max_tokens\":1500"),
        "params line: {block}"
    );
    let line = block
        .lines()
        .find(|l| l.contains("max_tokens chosen by:"))
        .unwrap_or_else(|| panic!("no origin line: {block}"));
    assert!(line.contains(&user.display().to_string()), "{line}");
}

#[test]
fn test_c3_an_out_of_range_value_should_make_check_exit_2_naming_file_and_key() {
    for (raw, in_project) in [
        ("[memory]\nmax_tokens = 199\n", false),
        ("[memory]\nmax_tokens = 32001\n", false),
        ("[memory]\nmax_tokens = 100\n", true),
    ] {
        let e = Env::new();
        let path = if in_project {
            e.project_config(raw)
        } else {
            e.user_config(raw)
        };
        let out = e.run(&["strategies", "--check"]);
        assert_eq!(out.status.code(), Some(2), "{raw}");
        let err = String::from_utf8_lossy(&out.stderr).into_owned();
        assert!(
            err.contains(&path.display().to_string()),
            "names the file: {err}"
        );
        assert!(
            err.contains("memory.max_tokens") && err.contains("200") && err.contains("32000"),
            "{err}"
        );
    }
}
