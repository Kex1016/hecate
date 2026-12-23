//! xdg-session-management: apps get their windows back where they were.
//!
//! A slot: nothing is built yet and no global is offered. `docs/protocols.md` lists the globals,
//! and a test compares it with the registry.

use smithay::reexports::wayland_server::DisplayHandle;

#[derive(Debug)]
pub struct SessionManagementState {}

impl SessionManagementState {
    pub fn new(_display: &DisplayHandle) -> Self {
        Self {}
    }
}
