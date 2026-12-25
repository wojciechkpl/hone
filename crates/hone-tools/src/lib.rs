mod command_run;
mod error;
mod file;
mod git;
pub mod handoff;
pub mod lsp;
pub mod memory;
pub mod policy_gate;
pub mod redact;
mod registry;
mod screen;
mod shell;
mod subjects;
mod traits;
pub mod web;

pub use command_run::{
    ProcessGroupGuard, RunCommandError, install_panic_cleanup, kill_commands_and_reraise,
    kill_running_commands, kill_shell_commands, panic_ends_process, run_command, signal_is_ignored,
    stop_groups_on_panic,
};
pub use error::ToolError;
pub use memory::MemoryReadTool;
pub use handoff::HandoffTool;
pub use file::{EditFileTool, GlobTool, GrepTool, MultiEditTool, PatchTool, ReadFileTool, WriteFileTool};
pub use git::{
    AutoCommitter, GitBranchTool, GitCheckoutTool, GitCommitTool, GitDiffTool, GitRedoTool,
    GitStatusTool, GitUndoTool, UndoStack,
};
pub use lsp::{
    AutoFixLoop, AutoFixResult, CodeAction, Diagnostic, DiagnosticSeverity, Language, LspBridge,
    LspCodeActionTool, LspDiagnosticsTool, LspHoverTool, MockLspBridge, StdioLspBridge,
    UnavailableLspBridge, detect_language, find_on_path, find_server, server_command,
};
pub use registry::{ToolRegistry, ToolRegistryBuilder};
pub use screen::{ComputerControlTool, ScreenCaptureTool};
pub use shell::ShellTool;
pub use shell::validation::{CommandIntent, ValidationResult};
pub use shell::{
    EXTRA_READ_ENV, HOME_READ_DIRS, SANDBOX_ENFORCE_ENV, SYSTEM_READ_ROOTS, WRITE_DEVICES,
    parse_extra_read, sandbox_enforced, shell_sandbox_policy,
};
pub use subjects::{
    ShellParse, SubjectContext, ToolSubjects, lexical_subject_path, parse_shell, subject_path,
};
pub use traits::{Tool, ToolContext, ToolInput, ToolOutput};
pub use web::{SearchResult, WebFetchTool, WebSearchTool};
