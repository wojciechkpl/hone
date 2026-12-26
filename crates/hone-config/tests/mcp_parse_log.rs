#![allow(clippy::expect_used, clippy::unwrap_used, clippy::panic)]
//! docs/plans/debug-redact-spec.md: a malformed MCP file must not leak its values into the
//! "failed to parse MCP config" warning (serde_json quotes the offending value).

use std::io::Write;
use std::path::Path;
use std::sync::{Arc, Mutex};

use hone_config::McpConfig;

const SECRET: &str = "ghp_SECRET123";

#[derive(Clone, Default)]
struct Buf(Arc<Mutex<Vec<u8>>>);

impl Write for Buf {
    fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
        self.0.lock().unwrap().extend_from_slice(b);
        Ok(b.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

impl<'a> tracing_subscriber::fmt::MakeWriter<'a> for Buf {
    type Writer = Buf;
    fn make_writer(&'a self) -> Buf {
        self.clone()
    }
}

/// Run `f` and return everything logged (all levels) while it ran.
fn capture<T>(f: impl FnOnce() -> T) -> (T, String) {
    let buf = Buf::default();
    let sub = tracing_subscriber::fmt()
        .with_writer(buf.clone())
        .with_max_level(tracing::Level::TRACE)
        .with_ansi(false)
        .finish();
    let out = tracing::subscriber::with_default(sub, f);
    let text = String::from_utf8(buf.0.lock().unwrap().clone()).unwrap();
    (out, text)
}

/// Bad value sits on line 3 so the reported line is distinctive.
const BAD_ENV: &str = "{\n  \"mcpServers\": {\n    \"gh\": {\"command\": \"npx\", \"env\": \"GITHUB_TOKEN=ghp_SECRET123\"}\n  }\n}\n";
const BAD_ARGS: &str = "{\n  \"mcpServers\": {\n    \"gh\": {\"command\": \"npx\", \"args\": \"--token=ghp_SECRET123\"}\n  }\n}\n";

fn write(dir: &Path, name: &str, body: &str) -> std::path::PathBuf {
    let p = dir.join(name);
    std::fs::write(&p, body).unwrap();
    p
}

fn check_log(log: &str, path: &Path) {
    assert!(!log.contains(SECRET), "secret leaked into the log: {log}");
    assert!(
        log.contains("failed to parse MCP config"),
        "no parse warning: {log}"
    );
    assert!(
        log.contains(&path.display().to_string()),
        "path missing: {log}"
    );
    assert!(log.contains("line 3"), "line number missing: {log}");
}

fn global_case(body: &str) {
    let dir = tempfile::tempdir().unwrap();
    let p = write(dir.path(), "mcp.json", body);
    let (load, log) = capture(|| McpConfig::load_for_project(Some(&p), None, false));
    assert!(load.config.mcp_servers.is_empty());
    check_log(&log, &p);
}

fn project_case(body: &str) {
    let dir = tempfile::tempdir().unwrap();
    let p = write(dir.path(), "mcp.json", body);
    let (load, log) = capture(|| McpConfig::load_for_project(None, Some(&p), true));
    assert!(load.config.mcp_servers.is_empty());
    check_log(&log, &p);
}

#[test]
fn global_file_with_env_as_a_string_does_not_log_the_secret() {
    global_case(BAD_ENV);
}

#[test]
fn project_file_with_env_as_a_string_does_not_log_the_secret() {
    project_case(BAD_ENV);
}

#[test]
fn global_file_with_args_as_a_string_does_not_log_the_secret() {
    global_case(BAD_ARGS);
}

#[test]
fn project_file_with_args_as_a_string_does_not_log_the_secret() {
    project_case(BAD_ARGS);
}

#[test]
fn malformed_file_still_loads_nothing_and_does_not_panic() {
    let dir = tempfile::tempdir().unwrap();
    let p = write(dir.path(), "mcp.json", BAD_ENV);
    let (load, log) = capture(|| McpConfig::load_for_project(Some(&p), Some(&p), true));
    assert!(load.config.mcp_servers.is_empty());
    assert!(load.warnings.is_empty(), "{:?}", load.warnings);
    assert!(log.contains("failed to parse MCP config"), "{log}");
}
