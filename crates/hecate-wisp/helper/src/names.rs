//! The names the helper, its callers and the polkit policy agree on.

/// The bus name the helper owns on the system bus.
pub const BUS_NAME: &str = "org.hecate.WispHelper";
pub const OBJECT_PATH: &str = "/org/hecate/WispHelper";
pub const INTERFACE: &str = "org.hecate.WispHelper1";
/// Prefix of the D-Bus errors the helper returns.
pub const ERROR_PREFIX: &str = "org.hecate.WispHelper.Error";

/// One polkit action per verb (`dist/org.hecate.wisp.policy`).
pub const ACTION_SIGNAL: &str = "org.hecate.wisp.signal";
pub const ACTION_RENICE: &str = "org.hecate.wisp.renice";
pub const ACTION_IOPRIO: &str = "org.hecate.wisp.ioprio";
pub const ACTION_UNIT_STOP: &str = "org.hecate.wisp.unit-stop";
pub const ACTION_UNIT_KILL: &str = "org.hecate.wisp.unit-kill";
pub const ACTION_UNIT_WEIGHT: &str = "org.hecate.wisp.unit-weight";

/// Every action, for the policy file's test.
pub const ACTIONS: [&str; 6] = [
    ACTION_SIGNAL,
    ACTION_RENICE,
    ACTION_IOPRIO,
    ACTION_UNIT_STOP,
    ACTION_UNIT_KILL,
    ACTION_UNIT_WEIGHT,
];
