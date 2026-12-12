//! `moe.haiiro.hecate.Crossroads1` at `/moe/haiiro/hecate/Crossroads`: Crossroads' own
//! interface, for the shell (S3's session menu).
//!
//! | Member | What |
//! | --- | --- |
//! | `Inhibitors() -> a(ssus)` | every portal inhibition: app id, window, flags (1 logout, 2 user switch, 4 suspend, 8 idle), reason |
//! | `InhibitorsChanged(a(ssus))` | the same list, whenever it changes |
//! | `QueryEnd(u what) -> a(ssus)` | the session is about to end (`what`: 1 logout, 2 user switch, 0 both): monitors get query-end, Crossroads waits up to 5 s for them, then returns the inhibitions that block `what` |
//! | `EndSession()` | monitors get ending |
//! | `CancelEnd()` | monitors get running again |
//!
//! The bus name is the portal's (`org.freedesktop.impl.portal.desktop.hecate`), so calling it
//! starts Crossroads like the frontend does.

use std::sync::Arc;

use zbus::interface;
use zbus::object_server::SignalEmitter;

use crate::inhibit::{ENDING, Inhibits, Listed, QUERY_END_WAIT, RUNNING};

pub const PATH: &str = "/moe/haiiro/hecate/Crossroads";
pub const INTERFACE: &str = "moe.haiiro.hecate.Crossroads1";

/// An inhibition on the wire: (app id, window, flags, reason).
pub type Wire = (String, String, u32, String);

pub fn wire(list: &[Listed]) -> Vec<Wire> {
    list.iter()
        .map(|l| (l.app_id.clone(), l.window.clone(), l.flags, l.reason.clone()))
        .collect()
}

pub struct Interface(pub Arc<Inhibits>);

#[interface(name = "moe.haiiro.hecate.Crossroads1")]
impl Interface {
    fn inhibitors(&self) -> Vec<Wire> {
        wire(&self.0.list())
    }

    async fn query_end(&self, what: u32) -> Vec<Wire> {
        wire(&self.0.query_end(what, QUERY_END_WAIT).await)
    }

    async fn end_session(&self) {
        self.0.set_session_state(ENDING).await;
    }

    async fn cancel_end(&self) {
        self.0.set_session_state(RUNNING).await;
    }

    #[zbus(signal)]
    pub async fn inhibitors_changed(emitter: &SignalEmitter<'_>, inhibitors: Vec<Wire>) -> zbus::Result<()>;
}
