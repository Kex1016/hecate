//! IPC: control socket server and payload builders. Types live in the `hecate-ipc` crate.

pub mod activity;
pub mod client;
pub mod frame_rate;
pub mod payload;
pub mod server;

pub use server::IpcServer;
