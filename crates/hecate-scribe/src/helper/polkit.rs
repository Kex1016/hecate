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

/// The longest path shown whole; a longer one loses its middle.
const LONGEST: usize = 160;

/// The prompt's words: the path being written, so the password is given for that file. Any
/// program of the user can call the helper, so they don't say it is Scribe, and nothing in the
/// path (line breaks, direction marks, quotes, polkit's `$(…)`) can rewrite them.
pub fn message(path: &str) -> String {
    let mut shown: Vec<String> = path
        .chars()
        .map(|c| match c {
            '\n' => "\\n".to_owned(),
            '\t' => "\\t".to_owned(),
            '\r' => "\\r".to_owned(),
            '\u{201c}' | '\u{201d}' | '$' | '\u{2028}'..='\u{202e}' | '\u{2066}'..='\u{2069}'
            // nothing to see at all
            | '\u{61c}' | '\u{200b}' | '\u{200e}' | '\u{200f}' | '\u{2060}' | '\u{feff}' => {
                format!("\\u{{{:x}}}", c as u32)
            }
            c if c.is_control() => format!("\\u{{{:x}}}", c as u32),
            c => c.to_string(),
        })
        .collect();
    if shown.len() > LONGEST {
        let end = shown.len() - LONGEST / 2;
        shown.splice(LONGEST / 2..end, ["\u{2026}".to_owned()]);
    }
    format!("Write the file \u{201c}{}\u{201d} as root", shown.concat())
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

#[cfg(test)]
mod tests {
    use super::*;

    /// A kept answer would let other programs of the user save files without a prompt.
    #[test]
    fn every_save_asks_for_an_admin() {
        let policy = include_str!("../../dist/org.hecate.scribe.policy");
        assert_eq!(policy.matches("<action ").count(), 1);
        assert!(policy.contains(&format!("<action id=\"{}\">", crate::helper::ACTION)));
        for who in ["any", "inactive", "active"] {
            let rule = format!("<allow_{who}>auth_admin</allow_{who}>");
            assert_eq!(policy.matches(&rule).count(), 1, "{who}");
        }
    }

    #[test]
    fn a_path_can_not_rewrite_the_prompt() {
        let m = message("/etc/hosts");
        assert!(
            m.contains("\u{201c}/etc/hosts\u{201d}") && m.contains("as root"),
            "{m}"
        );
        assert!(!m.contains("Scribe"), "any program can ask: {m}");
        let m = message("/etc/x\nScribe wants to save /home/me/notes\u{202e}.sh");
        assert!(!m.contains(['\n', '\u{202e}']), "{m}");
        // two names that differ in something nobody sees don't read the same
        for c in ['\u{200b}', '\u{200e}', '\u{61c}', '\u{2060}', '\u{feff}'] {
            assert!(!message(&format!("/etc/x{c}")).contains(c));
        }
        // a long path keeps its folder and its end in sight
        let m = message(&format!("/etc/profile.d/{}.sh", "x".repeat(250)));
        assert!(m.chars().count() < 260, "{m}");
        assert!(m.contains("/etc/profile.d/") && m.contains("x.sh\u{201d}"), "{m}");
    }
}
