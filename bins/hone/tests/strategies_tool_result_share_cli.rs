#![cfg(unix)]
#![allow(clippy::expect_used, clippy::unwrap_used, clippy::panic)]
//! C4 of `docs/plans/harness-p0-2026-12.md` (P0-C): `hone strategies` shows `tool_result_max_share`
//! with its origin. The plan names no slot, so the tests look for the slot whose `params` has a
//! `tool_result_max_share` key (`--json`: `params.tool_result_max_share` and `param_origins.tool_result_max_share`;
//! text: the key and a `tool_result_max_share chosen by: <origin>` line in that slot's block, as for
//! `max_tokens`).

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

fn file(p: &Path) -> String {
    format!("file:{}", p.display())
}

fn slot_with_calibrate(v: &Value) -> &Value {
    v["slots"]
        .as_array()
        .unwrap()
        .iter()
        .find(|s| s["params"].get("tool_result_max_share").is_some())
        .unwrap_or_else(|| panic!("no slot has a tool_result_max_share param: {v}"))
}

#[test]
fn test_c4_json_should_show_the_default_and_its_origin() {
    let v = Env::new().json();
    let s = slot_with_calibrate(&v);
    assert_eq!(s["params"]["tool_result_max_share"], 0.25);
    assert_eq!(s["param_origins"]["tool_result_max_share"], "default");
}

#[test]
fn test_c4_json_should_show_a_user_value_with_the_user_file_as_origin() {
    let e = Env::new();
    let user = e.user_config("[context]\ntool_result_max_share = 0.1\n");
    let v = e.json();
    let s = slot_with_calibrate(&v);
    assert_eq!(s["params"]["tool_result_max_share"], 0.1);
    assert_eq!(s["param_origins"]["tool_result_max_share"], file(&user));
}

#[test]
fn test_c4_json_should_show_a_lower_project_value() {
    let e = Env::new();
    let project = e.project_config("[context]\ntool_result_max_share = 0.1\n");
    let v = e.json();
    let s = slot_with_calibrate(&v);
    assert_eq!(s["params"]["tool_result_max_share"], 0.1);
    assert_eq!(s["param_origins"]["tool_result_max_share"], file(&project));
}

#[test]
fn test_c4_json_should_ignore_a_higher_project_value() {
    let e = Env::new();
    let user = e.user_config("[context]\ntool_result_max_share = 0.1\n");
    let project = e.project_config("[context]\ntool_result_max_share = 0.5\n");
    let v = e.json();
    let s = slot_with_calibrate(&v);
    assert_eq!(s["params"]["tool_result_max_share"], 0.1);
    assert_eq!(s["param_origins"]["tool_result_max_share"], file(&user));
    let w = v["warnings"].as_array().unwrap();
    assert_eq!(w.len(), 1, "{w:?}");
    assert_eq!(w[0]["path"], project.display().to_string());
}

#[test]
fn test_c4_text_should_show_the_key_and_its_origin() {
    let e = Env::new();
    let user = e.user_config("[context]\ntool_result_max_share = 0.1\n");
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
        .find(|b| b.contains("\"tool_result_max_share\":0.1"))
        .unwrap_or_else(|| panic!("no block shows tool_result_max_share:\n{s}"));
    let line = block
        .lines()
        .find(|l| l.contains("tool_result_max_share chosen by:"))
        .unwrap_or_else(|| panic!("no origin line: {block}"));
    assert!(line.contains(&user.display().to_string()), "{line}");
}
