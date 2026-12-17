//! Claude: the hook bridge (`ClaudeSessions.qml`), the ask runner (`ClaudeAsk.qml`) and the
//! usage meter (`ClaudeUsage.qml`). The panels that draw them are in `panels/claude`.

pub mod ask;
pub mod bridge;
pub mod parse;
pub mod runner;
pub mod usage;

pub use ask::Ask;
pub use bridge::Bridge;
pub use usage::Usage;

/// Held by the tests that set process-wide environment variables and drive a global service
/// handle (the bridge and the ask service), so they never run side by side.
#[cfg(test)]
pub(crate) static ENV_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
