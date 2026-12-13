//! Asking polkit whether the caller may save a file as root.

use std::collections::HashMap;

use zbus::proxy;
use zbus::zvariant::Value;

/// `(is_authorized, is_challenge, details)`.
pub type AuthResult = (bool, bool, HashMap<String, String>);

#[proxy(
    interface = "org.freedesktop.PolicyKit1.Authority",
    default_service = "org.freedesktop.PolicyKit1",
    default_path = "/org/freedesktop/PolicyKit1/Authority"
)]
pub trait Authority {
    fn check_authorization(
        &self,
        subject: &(&str, HashMap<&str, Value<'_>>),
        action_id: &str,
        details: HashMap<&str, &str>,
        flags: u32,
        cancellation_id: &str,
    ) -> zbus::Result<AuthResult>;
}

/// `AllowUserInteraction`: the agent in the caller's session may ask for the password.
const ALLOW_USER_INTERACTION: u32 = 1;

#[derive(Debug, thiserror::Error)]
pub enum Denied {
    #[error("not authorized to save {0} as root")]
    No(String),
    #[error("polkit could not be asked: {0}")]
    Unavailable(String),
}

/// The prompt's words: the path being written, so the password is given for that file.
pub fn message(path: &str) -> String {
    format!("Scribe wants to save {path} as root")
}

/// Whether the bus connection `sender` (a unique name) may save `path`. Polkit finds out who
/// that is from the bus itself, so the caller can't claim to be someone else. The path goes
/// into the prompt (`polkit.message`, honoured because the helper is the mechanism).
pub async fn check(conn: &zbus::Connection, sender: &str, path: &str) -> Result<(), Denied> {
    let proxy = AuthorityProxy::new(conn)
        .await
        .map_err(|e| Denied::Unavailable(e.to_string()))?;
    let subject = ("system-bus-name", HashMap::from([("name", Value::from(sender))]));
    let msg = message(path);
    let details = HashMap::from([("path", path), ("polkit.message", msg.as_str())]);
    match proxy
        .check_authorization(&subject, super::ACTION, details, ALLOW_USER_INTERACTION, "")
        .await
    {
        Ok((true, _, _)) => Ok(()),
        Ok(_) => Err(Denied::No(path.to_owned())),
        Err(e) => Err(Denied::Unavailable(e.to_string())),
    }
}
