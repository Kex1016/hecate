//! The native panels. Each task that ports a panel adds it to [`all`]; the core switches it
//! on while its name is in `nativeShell.panels`.

use crate::core::panel::Erased;

/// Every native panel, switched on or off by the core.
pub fn all() -> Vec<Box<dyn Erased>> {
    vec![Box::new(crate::core::probe::Probe::default())]
}
