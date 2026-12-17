//! hecate-shell: the native haiiro shell for hecate (iced on `iced_exwlshell`).
//!
//! - [`core`]: the process, panels, surfaces per output
//! - [`config`]: the shell's JSON config (`~/.config/illogical-impulse/config.json`), typed
//! - [`ipc`]: the shell's socket (the target names the binds use), and hecate's IPC
//! - [`panels`], [`services`]: what the shell draws and what it runs
//! - [`scripts`]: where the scripts it runs live

pub mod config;
pub mod core;
pub mod ipc;
pub mod panels;
pub mod scripts;
pub mod services;
