#![cfg(unix)]
#![allow(clippy::expect_used, clippy::unwrap_used, clippy::panic)]
//! B5 of `docs/plans/harness-p0-2026-12.md` (P0-B): `hone strategies` shows `calibrate_tokens`
//! with its origin. The plan names no slot, so the tests look for the slot whose `params` has a
//! `calibrate_tokens` key (`--json`: `params.calibrate_tokens` and `param_origins.calibrate_tokens`;
//! text: the key and a `calibrate_tokens chosen by: <origin>` line in that slot's block, as for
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
        .find(|s| s["params"].get("calibrate_tokens").is_some())
        .unwrap_or_else(|| panic!("no slot has a calibrate_tokens param: {v}"))
}

#[test]
fn test_b5_json_should_show_the_default_and_its_origin() {
    let v = Env::new().json();
    let s = slot_with_calibrate(&v);
    assert_eq!(s["params"]["calibrate_tokens"], true);
    assert_eq!(s["param_origins"]["calibrate_tokens"], "default");
}

#[test]
fn test_b5_json_should_show_a_user_value_with_the_user_file_as_origin() {
    let e = Env::new();
    let user = e.user_config("[context]\ncalibrate_tokens = false\n");
    let v = e.json();
    let s = slot_with_calibrate(&v);
    assert_eq!(s["params"]["calibrate_tokens"], false);
    assert_eq!(s["param_origins"]["calibrate_tokens"], file(&user));
}

#[test]
fn test_b5_json_should_show_a_project_value_that_turns_it_off() {
    let e = Env::new();
    let project = e.project_config("[context]\ncalibrate_tokens = false\n");
    let v = e.json();
    let s = slot_with_calibrate(&v);
    assert_eq!(s["params"]["calibrate_tokens"], false);
    assert_eq!(s["param_origins"]["calibrate_tokens"], file(&project));
}

#[test]
fn test_b5_json_should_ignore_a_project_value_that_turns_it_back_on() {
    let e = Env::new();
    let user = e.user_config("[context]\ncalibrate_tokens = false\n");
    let project = e.project_config("[context]\ncalibrate_tokens = true\n");
    let v = e.json();
    let s = slot_with_calibrate(&v);
    assert_eq!(s["params"]["calibrate_tokens"], false);
    assert_eq!(s["param_origins"]["calibrate_tokens"], file(&user));
    let w = v["warnings"].as_array().unwrap();
    assert_eq!(w.len(), 1, "{w:?}");
    assert_eq!(w[0]["path"], project.display().to_string());
}

#[test]
fn test_b5_text_should_show_the_key_and_its_origin() {
    let e = Env::new();
    let user = e.user_config("[context]\ncalibrate_tokens = false\n");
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
        .find(|b| b.contains("\"calibrate_tokens\":false"))
        .unwrap_or_else(|| panic!("no block shows calibrate_tokens:\n{s}"));
    let line = block
        .lines()
        .find(|l| l.contains("calibrate_tokens chosen by:"))
        .unwrap_or_else(|| panic!("no origin line: {block}"));
    assert!(line.contains(&user.display().to_string()), "{line}");
}
