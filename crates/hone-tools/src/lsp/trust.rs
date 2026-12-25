//! Pieces of the language-server trust gate (`docs/plans/lsp-trust-spec.md`).

use std::ffi::OsStr;
use std::path::{Path, PathBuf};

use async_trait::async_trait;

use super::bridge::{CodeAction, Diagnostic, LspBridge};
use super::detect::Language;
use crate::error::ToolError;

/// The language server command for `language`, if there is one.
pub fn server_command(language: Language) -> Option<&'static str> {
    match language {
        Language::Rust => Some("rust-analyzer"),
        Language::Python => Some("pyright-langserver"),
        Language::TypeScript | Language::JavaScript => Some("typescript-language-server"),
        Language::Go => Some("gopls"),
        _ => None,
    }
}

/// The first absolute `PATH` entry holding an executable regular file named `command`.
/// Empty and relative entries are skipped, so a repository can't supply the command.
pub fn find_on_path(command: &str, path_var: Option<&OsStr>) -> Option<PathBuf> {
    std::env::split_paths(path_var?)
        .filter(|dir| dir.is_absolute())
        .map(|dir| dir.join(command))
        .find(|p| std::fs::metadata(p).is_ok_and(|m| is_executable_file(&m)))
}

/// The server for `language` on `path_var`. For Rust, a `rust-analyzer` that is rustup's proxy
/// (a link to `rustup`) only counts when a toolchain under `rustup_home` really has the
/// component; nothing is ever run.
pub fn find_server(
    language: Language,
    path_var: Option<&OsStr>,
    rustup_home: Option<&Path>,
) -> Option<PathBuf> {
    let found = find_on_path(server_command(language)?, path_var)?;
    if language == Language::Rust
        && is_rustup_proxy(&found)
        && !has_rust_analyzer_component(rustup_home?)
    {
        return None;
    }
    Some(found)
}

/// True when `path` is a link to `rustup` (by canonical name, or same file as a sibling `rustup`).
fn is_rustup_proxy(path: &Path) -> bool {
    if std::fs::canonicalize(path)
        .ok()
        .and_then(|c| c.file_name().map(|n| n == "rustup"))
        .unwrap_or(false)
    {
        return true;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if let (Ok(a), Some(dir)) = (std::fs::metadata(path), path.parent())
            && let Ok(b) = std::fs::metadata(dir.join("rustup"))
        {
            return a.dev() == b.dev() && a.ino() == b.ino();
        }
    }
    false
}

/// Some `<rustup_home>/toolchains/*/bin/rust-analyzer` is an executable regular file.
fn has_rust_analyzer_component(rustup_home: &Path) -> bool {
    std::fs::read_dir(rustup_home.join("toolchains")).is_ok_and(|entries| {
        entries.flatten().any(|e| {
            std::fs::metadata(e.path().join("bin/rust-analyzer"))
                .is_ok_and(|m| is_executable_file(&m))
        })
    })
}

#[cfg(unix)]
fn is_executable_file(m: &std::fs::Metadata) -> bool {
    use std::os::unix::fs::PermissionsExt;
    m.is_file() && m.permissions().mode() & 0o111 != 0
}

/// No execute bit outside unix: a regular file counts.
#[cfg(not(unix))]
fn is_executable_file(m: &std::fs::Metadata) -> bool {
    m.is_file()
}

/// A bridge that starts nothing and answers every call with an error naming the reason.
pub struct UnavailableLspBridge {
    reason: String,
}

impl UnavailableLspBridge {
    pub fn new(reason: impl Into<String>) -> Self {
        Self {
            reason: reason.into(),
        }
    }

    fn err(&self) -> ToolError {
        ToolError::Other(self.reason.clone())
    }
}

#[async_trait]
impl LspBridge for UnavailableLspBridge {
    async fn diagnostics(&self, _file: &Path) -> Result<Vec<Diagnostic>, ToolError> {
        Err(self.err())
    }

    async fn hover(
        &self,
        _file: &Path,
        _line: u32,
        _col: u32,
    ) -> Result<Option<String>, ToolError> {
        Err(self.err())
    }

    async fn code_actions(
        &self,
        _file: &Path,
        _line: u32,
        _col: u32,
    ) -> Result<Vec<CodeAction>, ToolError> {
        Err(self.err())
    }
}
