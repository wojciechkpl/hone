#![allow(clippy::expect_used, clippy::unwrap_used, clippy::panic)]
//! docs/plans/desktop-parse-errors-spec.md: `mcp_install` never overwrites a
//! `.hone/mcp.json` that does not parse.

use hone_desktop_core::commands::mcp_install;

const FAKE_TOKEN: &str = "ghp_FAKE_TOKEN_123";

fn entry() -> serde_json::Value {
    serde_json::json!({"id": "fs", "command": "npx", "args": ["-y", "x"]})
}

/// Project folder holding `.hone/mcp.json` with `body`; returns (guard, root, file).
fn project_with(body: &[u8]) -> (tempfile::TempDir, String, std::path::PathBuf) {
    let tmp = tempfile::tempdir().unwrap();
    let hone = tmp.path().join(".hone");
    std::fs::create_dir(&hone).unwrap();
    let file = hone.join("mcp.json");
    std::fs::write(&file, body).unwrap();
    let root = tmp.path().display().to_string();
    (tmp, root, file)
}

// Trailing comma after the "git" entry: the syntax error is on line 3. The fake token
// is on another line of the same file.
const BAD: &str = "{\n  \"mcpServers\": {\n    \"git\": {\"command\": \"npx\",},\n    \"gh\": {\"command\": \"npx\", \"env\": {\"GITHUB_TOKEN\": \"ghp_FAKE_TOKEN_123\"}}\n  }\n}\n";

#[tokio::test]
async fn invalid_json_is_an_error_naming_path_and_line_without_quoting_the_file() {
    let (_t, root, file) = project_with(BAD.as_bytes());

    let err = mcp_install(root, entry(), None)
        .await
        .expect_err("a file that does not parse must not be overwritten");

    assert!(err.contains(&file.display().to_string()), "path: {err}");
    assert!(err.contains("not valid JSON"), "{err}");
    assert!(err.contains("line 3"), "line number: {err}");
    assert!(!err.contains(FAKE_TOKEN), "message quotes the file: {err}");
    assert!(
        !err.contains("GITHUB_TOKEN"),
        "message quotes the file: {err}"
    );
}

#[tokio::test]
async fn invalid_json_leaves_the_file_byte_for_byte_unchanged() {
    let (_t, root, file) = project_with(BAD.as_bytes());

    let _ = mcp_install(root.clone(), entry(), None).await;
    let _ = mcp_install(root, entry(), Some(true)).await;

    assert_eq!(std::fs::read(&file).unwrap(), BAD.as_bytes());
}

#[tokio::test]
async fn empty_file_counts_as_an_empty_object() {
    let (_t, root, file) = project_with(b"");

    mcp_install(root, entry(), None).await.expect("install ok");

    let v: serde_json::Value = serde_json::from_slice(&std::fs::read(&file).unwrap()).unwrap();
    assert_eq!(v["mcpServers"]["fs"]["command"], "npx");
}

#[tokio::test]
async fn whitespace_only_file_counts_as_an_empty_object() {
    let (_t, root, file) = project_with(b"  \n\t \r\n");

    mcp_install(root, entry(), None).await.expect("install ok");

    let v: serde_json::Value = serde_json::from_slice(&std::fs::read(&file).unwrap()).unwrap();
    assert_eq!(v["mcpServers"]["fs"]["command"], "npx");
}

// -- guards: these already hold today and must keep holding ---------------------------------

#[tokio::test]
async fn json_array_is_an_error_and_the_file_is_unchanged() {
    let body = b"[\n  {\"command\": \"npx\"}\n]\n";
    let (_t, root, file) = project_with(body);

    mcp_install(root, entry(), None)
        .await
        .expect_err("not an object");

    assert_eq!(std::fs::read(&file).unwrap(), body);
}

#[tokio::test]
async fn mcp_servers_as_a_string_is_an_error_and_the_file_is_unchanged() {
    let body = b"{\"mcpServers\": \"GITHUB_TOKEN=ghp_FAKE_TOKEN_123\"}\n";
    let (_t, root, file) = project_with(body);

    let err = mcp_install(root, entry(), None)
        .await
        .expect_err("mcpServers is not an object");

    assert!(!err.contains(FAKE_TOKEN), "{err}");
    assert_eq!(std::fs::read(&file).unwrap(), body);
}

#[tokio::test]
async fn valid_file_keeps_siblings_when_installing() {
    let body = r#"{"mcpServers": {"git": {"command": "npx"}}}"#;
    let (_t, root, file) = project_with(body.as_bytes());

    mcp_install(root, entry(), None).await.expect("install ok");

    let v: serde_json::Value = serde_json::from_slice(&std::fs::read(&file).unwrap()).unwrap();
    assert!(v["mcpServers"].get("git").is_some());
    assert!(v["mcpServers"].get("fs").is_some());
}
