pub mod auto_fix;
pub mod bridge;
pub mod detect;
pub mod mock;
pub mod stdio_bridge;
pub mod tools;
pub mod trust;

pub use auto_fix::{AutoFixLoop, AutoFixResult};
pub use bridge::{CodeAction, Diagnostic, DiagnosticSeverity, LspBridge};
pub use detect::{Language, detect_language};
pub use mock::MockLspBridge;
pub use stdio_bridge::StdioLspBridge;
pub use tools::{LspCodeActionTool, LspDiagnosticsTool, LspHoverTool};
pub use trust::{UnavailableLspBridge, find_on_path, find_server, server_command};
