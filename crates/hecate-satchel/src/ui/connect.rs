//! Connect to a server (`g n`, the SatchelConnect board): an address in the prompt line, the
//! saved ones above it (Tab cycles them, Enter mounts). GVfs mounts it (`gio mount`) and Satchel
//! goes to its FUSE folder. A server that wants a password gets the next question in the same
//! line. "Remember" (on; Alt+R turns it off) puts the address in the bookmarks Dolphin and GTK
//! share and the password in the keyring under GVfs's own schema, so the next mount doesn't ask.

use std::path::PathBuf;
use std::time::Duration;

use hecate_satchel::core::places::{Places, Target};
use hecate_satchel::core::vfs::Loc;
use hecate_satchel::core::vfs::gvfs::{self, Credentials};

use super::hints::Hint;
use super::prompt::{InputFor, Prompt};
use super::{App, Event, bus, fmt};
use crate::dbus::keyring::{self, Server};

/// How long a mount may take before it counts as failed (a server that never answers).
const DEADLINE: Duration = Duration::from_secs(45);

/// The schemes the board lists under the saved ones.
const SCHEMES: &[(&str, &str)] = &[
    ("sftp://", "ssh, keys from the agent"),
    ("smb://", "windows shares"),
    ("dav:// davs://", "webdav"),
    ("ftp:// mtp:// afc://", "ftp, phones, apple devices"),
];

/// Whether a failed mount failed for want of a password.
pub fn wants_password(err: &str) -> bool {
    let e = err.to_lowercase();
    [
        "password",
        "permission denied",
        "authenticat",
        "login",
        "access denied",
        "logon failure",
    ]
    .iter()
    .any(|w| e.contains(w))
}

/// The address as typed, made whole: `nas/media` stays as typed (gio says what's wrong), a
/// bare `host` gets `sftp://`.
pub fn normalise(text: &str) -> String {
    let t = text.trim();
    if t.contains("://") || t.is_empty() {
        t.to_string()
    } else {
        format!("sftp://{t}")
    }
}

impl App {
    pub fn open_connect(&mut self) {
        let places = Places::load(&self.dirs);
        let mounts = gvfs::mounts();
        self.connect_saved = places
            .bookmarks()
            .into_iter()
            .filter_map(|p| match p.target {
                Target::Uri(u)
                    if u.contains("://") && !u.starts_with("trash:") && !u.starts_with("recent:") =>
                {
                    Some(u)
                }
                _ => None,
            })
            .collect();
        let mut hints = vec![Hint::heading("saved · tab completes, enter mounts")];
        for (i, u) in self.connect_saved.iter().enumerate() {
            let host = Server::parse(u).map(|s| s.server);
            let mounted = mounts.iter().any(|m| host.is_some() && m.host == host);
            hints.push(Hint::new((i + 1).to_string(), u.clone()).note(if mounted { "mounted" } else { "" }));
        }
        hints.push(Hint::heading("schemes"));
        for (s, what) in SCHEMES {
            hints.push(Hint::new(*s, *what));
        }
        self.connect_hints = hints;
        let mut p = Prompt::input(InputFor::Connect { remember: true }, "");
        if let Prompt::Input { note, .. } = &mut p {
            *note = Some("mounted by GVfs and listed under remotes in goto; Alt+R: don't remember".into());
        }
        self.prompt = Some(p);
    }

    /// Mounts `uri` on a worker; [`Event::Connected`] says how it went.
    pub fn connect(&mut self, uri: String, remember: bool, password: Option<String>) {
        let uri = normalise(&uri);
        if uri.is_empty() {
            return;
        }
        self.say(format!("connecting to {uri}…"), false);
        std::thread::Builder::new()
            .name("satchel-connect".into())
            .spawn(move || {
                let server = Server::parse(&uri);
                let creds = Credentials {
                    user: server.as_ref().and_then(|s| s.user.clone()),
                    domain: server.as_ref().and_then(|s| s.domain.clone()),
                    password: password.clone(),
                };
                let result = gvfs::mount(&uri, &creds, DEADLINE).map_err(|e| e.to_string());
                bus::send(Event::Connected {
                    uri,
                    remember,
                    password,
                    result,
                });
            })
            .ok();
    }

    pub fn connected(
        &mut self,
        uri: String,
        remember: bool,
        password: Option<String>,
        result: Result<PathBuf, String>,
    ) {
        match result {
            Ok(path) => {
                self.cd(Loc::Local(path.clone()));
                if !remember {
                    self.say(format!("{uri} is mounted at {}", fmt::tilde(&path)), false);
                    return;
                }
                let mut places = Places::load(&self.dirs);
                let known = places
                    .bookmarks()
                    .iter()
                    .any(|p| p.target == Target::Uri(uri.clone()));
                if !known {
                    places.add_remote(&uri, None, super::goto::now());
                    if let Err(e) = places.save() {
                        self.say(format!("saving {uri} to the bookmarks: {e}"), true);
                        return;
                    }
                }
                match (password, Server::parse(&uri)) {
                    (Some(pw), Some(server)) => {
                        std::thread::Builder::new()
                            .name("satchel-keyring".into())
                            .spawn(move || {
                                let note = match keyring::store(&server, &pw) {
                                    Ok(()) => (
                                        format!("the keyring remembers the password for {}", server.server),
                                        false,
                                    ),
                                    Err(e) => (format!("the keyring didn't take the password: {e}"), true),
                                };
                                bus::send(Event::Notice(note.0, note.1));
                            })
                            .ok();
                    }
                    _ => self.say(format!("{uri} is mounted and remembered"), false),
                }
            }
            Err(e) if password.is_none() && wants_password(&e) => {
                let mut p = Prompt::input(
                    InputFor::ConnectPassword {
                        uri: uri.clone(),
                        remember,
                    },
                    "",
                );
                if let Prompt::Input { note, .. } = &mut p {
                    *note = Some(format!("{uri} asks for a password"));
                }
                self.prompt = Some(p);
            }
            Err(e) => self.say(e, true),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn auth_failures_ask_for_a_password_others_dont() {
        assert!(wants_password(
            "gio mount smb://nas/media: Failed to mount Windows share: Permission denied"
        ));
        assert!(wants_password("Password dialog cancelled"));
        assert!(!wants_password(
            "gio mount sftp://nowhere: Could not resolve hostname"
        ));
        assert!(!wants_password("timed out"));
    }

    #[test]
    fn a_bare_host_means_sftp() {
        assert_eq!(normalise(" universe.local "), "sftp://universe.local");
        assert_eq!(normalise("smb://nas/media"), "smb://nas/media");
        assert_eq!(normalise("  "), "");
    }
}
