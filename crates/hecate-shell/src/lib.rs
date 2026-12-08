//! hecate-shell: the native haiiro shell for hecate (iced on `iced_exwlshell`).
//!
//! - [`core`]: the process, panels, surfaces per output, the per-panel native switch
//! - [`config`]: the QML shell's JSON config, typed
//! - [`ipc`]: the shell's socket with the QML shell's target names, and hecate's IPC
//! - [`panels`], [`services`]: what later tasks port

pub mod config;
pub mod core;
pub mod ipc;
pub mod panels;
pub mod services;
