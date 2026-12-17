//! The names the helper, Satchel and the polkit policy agree on.

/// The bus name the helper owns on the system bus.
pub const BUS_NAME: &str = "org.hecate.SatchelHelper";
pub const OBJECT_PATH: &str = "/org/hecate/SatchelHelper";
pub const INTERFACE: &str = "org.hecate.SatchelHelper1";
/// Prefix of the D-Bus errors the helper returns.
pub const ERROR_PREFIX: &str = "org.hecate.SatchelHelper.Error";

/// One polkit action per verb (`dist/org.hecate.satchel.policy`).
pub const ACTION_COPY: &str = "org.hecate.satchel.copy";
pub const ACTION_MKDIR: &str = "org.hecate.satchel.mkdir";
pub const ACTION_RENAME: &str = "org.hecate.satchel.rename";
pub const ACTION_DELETE: &str = "org.hecate.satchel.delete";
pub const ACTION_CHMOD: &str = "org.hecate.satchel.chmod";
pub const ACTION_CHOWN: &str = "org.hecate.satchel.chown";

/// Every action, for the policy file's test.
pub const ACTIONS: [&str; 6] = [
    ACTION_COPY,
    ACTION_MKDIR,
    ACTION_RENAME,
    ACTION_DELETE,
    ACTION_CHMOD,
    ACTION_CHOWN,
];
