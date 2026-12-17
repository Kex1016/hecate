//! "Remember" on the connect prompt: the server's password goes to the user's keyring (the
//! Secret Service, gnome-keyring on CakeOS) under GVfs's own schema,
//! `org.gnome.keyring.NetworkPassword`, so the next `gio mount` of that server finds it
//! without asking, and so does Nautilus or anything else on GVfs. Never in a file.
//!
//! The session is `plain` (the secret crosses the session bus unencrypted, only the user's own
//! processes), as the shell's udisks keyring does. A locked keyring shows its own unlock
//! prompt; the item is made once the user answers it.

use std::collections::HashMap;

use zbus::blocking::Connection;
use zbus::zvariant::{OwnedObjectPath, OwnedValue, Value};

const DEST: &str = "org.freedesktop.secrets";
const SERVICE_PATH: &str = "/org/freedesktop/secrets";
const SERVICE: &str = "org.freedesktop.Secret.Service";
const COLLECTION: &str = "org.freedesktop.Secret.Collection";
const DEFAULT_COLLECTION: &str = "/org/freedesktop/secrets/aliases/default";
const SCHEMA: &str = "org.gnome.keyring.NetworkPassword";

/// The parts of an address GVfs looks a password up by.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Server {
    pub protocol: String,
    pub server: String,
    pub user: Option<String>,
    pub port: Option<u16>,
    pub domain: Option<String>,
}

impl Server {
    /// `sftp://cakes@universe.local:2222/srv` -> sftp, universe.local, cakes, 2222. `None` for
    /// anything without a host.
    pub fn parse(uri: &str) -> Option<Server> {
        let (scheme, rest) = uri.split_once("://")?;
        let authority = rest.split('/').next()?;
        let (userinfo, hostport) = match authority.rsplit_once('@') {
            Some((u, h)) => (Some(u), h),
            None => (None, authority),
        };
        let (host, port) = if let Some(v6) = hostport.strip_prefix('[') {
            let (h, after) = v6.split_once(']')?;
            (
                h.to_string(),
                after.strip_prefix(':').and_then(|p| p.parse().ok()),
            )
        } else {
            match hostport.rsplit_once(':') {
                Some((h, p)) => (h.to_string(), Some(p.parse().ok()?)),
                None => (hostport.to_string(), None),
            }
        };
        if host.is_empty() {
            return None;
        }
        let decode = |s: &str| {
            String::from_utf8_lossy(&hecate_satchel::core::open::uri::percent_decode(s)).into_owned()
        };
        // smb's `DOMAIN;user`
        let (domain, user) = match userinfo.map(|u| u.split(':').next().unwrap_or(u)) {
            Some(u) => match u.split_once(';') {
                Some((d, u)) => (Some(decode(d)), Some(decode(u))),
                None => (None, Some(decode(u))),
            },
            None => (None, None),
        };
        Some(Server {
            protocol: scheme.to_ascii_lowercase(),
            server: host.to_ascii_lowercase(),
            user: user.filter(|u| !u.is_empty()),
            port,
            domain,
        })
    }

    fn attributes(&self) -> HashMap<&'static str, String> {
        let mut a = HashMap::from([
            ("xdg:schema", SCHEMA.to_string()),
            ("protocol", self.protocol.clone()),
            ("server", self.server.clone()),
        ]);
        if let Some(u) = &self.user {
            a.insert("user", u.clone());
        }
        if let Some(d) = &self.domain {
            a.insert("domain", d.clone());
        }
        if let Some(p) = self.port {
            a.insert("port", p.to_string());
        }
        a
    }
}

/// Puts `password` in the default collection for `server` (replacing an older one). Returns
/// once the item is made, or once the keyring's unlock prompt is up.
pub fn store(server: &Server, password: &str) -> Result<(), String> {
    let conn = Connection::session().map_err(|e| e.to_string())?;
    let reply = conn
        .call_method(
            Some(DEST),
            SERVICE_PATH,
            Some(SERVICE),
            "OpenSession",
            &("plain", Value::from("")),
        )
        .map_err(|e| e.to_string())?;
    let (_, session): (OwnedValue, OwnedObjectPath) =
        reply.body().deserialize().map_err(|e| e.to_string())?;
    let label = match &server.user {
        Some(u) => format!("{u}@{} ({})", server.server, server.protocol),
        None => format!("{} ({})", server.server, server.protocol),
    };
    let mut props: HashMap<&str, Value<'_>> = HashMap::new();
    props.insert("org.freedesktop.Secret.Item.Label", Value::from(label));
    props.insert(
        "org.freedesktop.Secret.Item.Attributes",
        Value::from(server.attributes()),
    );
    let secret = (
        &session,
        Vec::<u8>::new(),
        password.as_bytes().to_vec(),
        "text/plain",
    );
    let reply = conn
        .call_method(
            Some(DEST),
            DEFAULT_COLLECTION,
            Some(COLLECTION),
            "CreateItem",
            &(props, secret, true),
        )
        .map_err(|e| e.to_string())?;
    let (_item, prompt): (OwnedObjectPath, OwnedObjectPath) =
        reply.body().deserialize().map_err(|e| e.to_string())?;
    if prompt.as_str() != "/" {
        // the keyring is locked: its own prompt asks, and makes the item when answered
        conn.call_method(
            Some(DEST),
            prompt.as_str(),
            Some("org.freedesktop.Secret.Prompt"),
            "Prompt",
            &("",),
        )
        .map_err(|e| e.to_string())?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn addresses_split_into_gvfs_attributes() {
        let s = Server::parse("sftp://cakes@Universe.local:2222/srv/media").unwrap();
        assert_eq!(s.protocol, "sftp");
        assert_eq!(s.server, "universe.local");
        assert_eq!(s.user.as_deref(), Some("cakes"));
        assert_eq!(s.port, Some(2222));
        let a = s.attributes();
        assert_eq!(a["xdg:schema"], SCHEMA);
        assert_eq!(a["port"], "2222");

        let s = Server::parse("smb://WORK;david@nas/media").unwrap();
        assert_eq!(s.domain.as_deref(), Some("WORK"));
        assert_eq!(s.user.as_deref(), Some("david"));
        assert_eq!(s.port, None);

        let s = Server::parse("davs://[fe80::1]:8443/dav").unwrap();
        assert_eq!(s.server, "fe80::1");
        assert_eq!(s.port, Some(8443));

        assert_eq!(Server::parse("trash:///"), None);
        assert_eq!(Server::parse("not an address"), None);
        assert_eq!(Server::parse("ftp://host:notaport/"), None);
    }
}
