//! Asking polkit whether the caller may do something.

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

/// Why a call was not authorized.
#[derive(Debug, thiserror::Error)]
pub enum Denied {
    #[error("not authorized for {0}")]
    No(String),
    #[error("polkit could not be asked: {0}")]
    Unavailable(String),
}

/// Whether the bus connection `sender` (a unique name) may do `action`. Polkit finds out who
/// that is from the bus itself, so the caller can't claim to be someone else. `message` says what
/// exactly it is for ([`crate::message`]); it takes the place of the action's own words in the
/// prompt (`polkit.message`, honoured because the helper is the mechanism).
pub async fn check(conn: &zbus::Connection, sender: &str, action: &str, message: &str) -> Result<(), Denied> {
    let proxy = AuthorityProxy::new(conn)
        .await
        .map_err(|e| Denied::Unavailable(e.to_string()))?;
    let subject = ("system-bus-name", HashMap::from([("name", Value::from(sender))]));
    let details = HashMap::from([("polkit.message", message)]);
    match proxy
        .check_authorization(&subject, action, details, ALLOW_USER_INTERACTION, "")
        .await
    {
        Ok((true, _, _)) => Ok(()),
        Ok(_) => Err(Denied::No(action.to_owned())),
        Err(e) => Err(Denied::Unavailable(e.to_string())),
    }
}
