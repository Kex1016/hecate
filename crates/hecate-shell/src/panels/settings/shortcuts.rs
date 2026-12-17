//! Settings › shortcuts: the global shortcuts programs got through the portal (Crossroads'
//! GlobalShortcuts, `moe.haiiro.hecate.Shortcuts1`). One section per program, a row per
//! shortcut with its key, "change" (then press the chord) and "unbind", and "forget" for the
//! program, which makes it ask again next time. Changes reach a running program at once.
//!
//! hecate's own binds are not here: they are the config's (`binds`).

use haiiro_iced::Ink;
use serde::Deserialize;

use super::items::{Btn, Column, Control, Entry, Op, Setting, btn};
use super::{Message, Settings};
use crate::panels::portal::chord;

const DEST: &str = "org.freedesktop.impl.portal.desktop.hecate";
const PATH: &str = "/moe/haiiro/hecate/Crossroads";
const IFACE: &str = "moe.haiiro.hecate.Shortcuts1";

#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
pub struct Shortcut {
    pub id: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub key: String,
}

#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
pub struct App {
    pub app_id: String,
    #[serde(default)]
    pub app_name: String,
    #[serde(default)]
    pub running: bool,
    #[serde(default)]
    pub kept: bool,
    #[serde(default)]
    pub shortcuts: Vec<Shortcut>,
}

/// The page's state.
#[derive(Debug, Clone, Default)]
pub struct Clients {
    pub apps: Vec<App>,
    /// Crossroads couldn't be asked, or refused the last change.
    pub error: Option<String>,
    /// Waiting for the chord of (app id, shortcut id).
    pub listen: Option<(String, String)>,
    pub loaded: bool,
}

async fn call<R>(
    method: &str,
    body: &(impl serde::Serialize + zbus::zvariant::DynamicType),
) -> Result<R, String>
where
    R: for<'d> zbus::zvariant::DynamicDeserialize<'d>,
{
    let conn = crate::services::hub::bus::session()
        .await
        .map_err(|e| e.to_string())?;
    let reply = conn
        .call_method(Some(DEST), PATH, Some(IFACE), method, body)
        .await
        .map_err(|e| match e {
            zbus::Error::MethodError(name, _, _) if name.as_str().ends_with("ServiceUnknown") => {
                "Crossroads isn't running".to_owned()
            }
            e => e.to_string(),
        })?;
    reply.body().deserialize::<R>().map_err(|e| e.to_string())
}

/// What Crossroads lists.
pub async fn list() -> Result<Vec<App>, String> {
    let text: String = call("List", &()).await?;
    serde_json::from_str(&text).map_err(|e| e.to_string())
}

/// Change one ("" unbinds): why not, or "".
pub async fn set(app_id: String, id: String, key: String) -> Result<String, String> {
    call("Set", &(app_id.as_str(), id.as_str(), key.as_str())).await
}

pub async fn forget(app_id: String) -> Result<(), String> {
    call::<()>("Forget", &(app_id.as_str(),)).await
}

/// Ask Crossroads again; the answer comes back as [`Message::Shortcuts`].
pub fn fetch() -> iced::Task<Message> {
    iced::Task::perform(
        async {
            crate::services::hub::runtime()
                .spawn(list())
                .await
                .unwrap_or_else(|e| Err(e.to_string()))
        },
        Message::Shortcuts,
    )
}

/// Run a change, then list again.
pub fn change(app_id: String, id: String, key: String) -> iced::Task<Message> {
    iced::Task::perform(
        async move {
            crate::services::hub::runtime()
                .spawn(set(app_id, id, key))
                .await
                .unwrap_or_else(|e| Err(e.to_string()))
        },
        Message::ShortcutSet,
    )
}

pub fn drop_app(app_id: String) -> iced::Task<Message> {
    iced::Task::perform(
        async move {
            crate::services::hub::runtime()
                .spawn(forget(app_id))
                .await
                .unwrap_or_else(|e| Err(e.to_string()))
                .map(|()| String::new())
        },
        Message::ShortcutSet,
    )
}

/// The row id of a shortcut, and of a program's "forget" row.
fn row_id(app: &str, id: &str) -> String {
    format!("sc:{app}\u{1f}{id}")
}

impl Settings {
    pub(super) fn shortcut_columns(&self) -> Vec<Column> {
        let c = &self.clients;
        let mut col: Column = vec![Entry::Section("global shortcuts".into())];
        col.push(Entry::Note {
            text: "Keys programs asked for through the portal, kept until you change them. \
                   Enter on a key, then press the chord; hecate's own binds are in the config."
                .into(),
            ink: Ink::Subtle,
            code: false,
        });
        if let Some(e) = &c.error {
            col.push(Entry::Note {
                text: e.clone(),
                ink: Ink::Love,
                code: false,
            });
        }
        if c.loaded && c.apps.is_empty() && c.error.is_none() {
            col.push(Entry::Note {
                text: "No program has asked for one yet.".into(),
                ink: Ink::Text,
                code: true,
            });
        }
        for app in &c.apps {
            let name = if app.app_id.is_empty() {
                "programs without an id".to_owned()
            } else if app.app_name.is_empty() {
                app.app_id.clone()
            } else {
                app.app_name.to_lowercase()
            };
            let state = if app.running { " · running" } else { "" };
            col.push(Entry::Section(format!("{name}{state}")));
            for s in &app.shortcuts {
                let listening = c.listen.as_ref() == Some(&(app.app_id.clone(), s.id.clone()));
                let lead = if listening {
                    ("press a chord…".to_owned(), Ink::Gold)
                } else if s.key.is_empty() {
                    ("unbound".to_owned(), Ink::Subtle)
                } else {
                    (chord::words(&s.key), Ink::Text)
                };
                let mut unbind = btn("unbind", Ink::Love);
                unbind.enabled = !s.key.is_empty();
                let name = if s.description.is_empty() {
                    s.id.clone()
                } else {
                    s.description.to_lowercase()
                };
                let mut row = Setting::new(
                    row_id(&app.app_id, &s.id),
                    &name,
                    Control::Buttons {
                        lead: Some(lead),
                        buttons: vec![btn("change", Ink::Gold), unbind],
                    },
                    Op::Shortcut(app.app_id.clone(), s.id.clone()),
                );
                row.enabled = app.kept || app.running;
                col.push(Entry::Setting(Box::new(row)));
            }
            if app.kept {
                let mut row = Setting::new(
                    row_id(&app.app_id, ""),
                    "forget",
                    Control::Buttons {
                        lead: None,
                        buttons: vec![Btn {
                            label: "forget".into(),
                            ink: Ink::Muted,
                            enabled: true,
                        }],
                    },
                    Op::ShortcutForget(app.app_id.clone()),
                );
                row.desc =
                    "It asks for its shortcuts again next time; keys it holds now stay until it quits."
                        .into();
                col.push(Entry::Setting(Box::new(row)));
            }
        }
        vec![col]
    }

    /// The buttons of a shortcut row: 0 change (listen), 1 unbind.
    pub(super) fn shortcut_press(&mut self, op: &Op, button: usize) -> iced::Task<Message> {
        match op {
            Op::Shortcut(app, id) if button == 0 => {
                self.clients.listen = Some((app.clone(), id.clone()));
                iced::Task::none()
            }
            Op::Shortcut(app, id) => {
                self.clients.listen = None;
                change(app.clone(), id.clone(), String::new())
            }
            Op::ShortcutForget(app) => drop_app(app.clone()),
            _ => iced::Task::none(),
        }
    }

    /// A key while listening: the chord, or why it can't be one. Esc stops listening.
    pub(super) fn shortcut_key(
        &mut self,
        key: &iced::keyboard::Key,
        mods: iced::keyboard::Modifiers,
    ) -> iced::Task<Message> {
        use iced::keyboard::{Key, key::Named};
        let Some((app, id)) = self.clients.listen.clone() else {
            return iced::Task::none();
        };
        if matches!(key, Key::Named(Named::Escape)) && mods.is_empty() {
            self.clients.listen = None;
            return iced::Task::none();
        }
        if matches!(
            key,
            Key::Named(
                Named::Shift | Named::Control | Named::Alt | Named::Super | Named::Meta | Named::AltGraph
            )
        ) {
            return iced::Task::none();
        }
        self.clients.listen = None;
        match chord::chord(key, mods) {
            Ok(k) => change(app, id, k),
            Err(e) => {
                self.clients.error = Some(e);
                iced::Task::none()
            }
        }
    }

    pub(super) fn shortcuts_listed(&mut self, r: Result<Vec<App>, String>) {
        self.clients.loaded = true;
        match r {
            Ok(apps) => {
                self.clients.apps = apps;
                if self
                    .clients
                    .error
                    .as_deref()
                    .is_some_and(|e| e.contains("isn't running"))
                {
                    self.clients.error = None;
                }
            }
            Err(e) => {
                self.clients.apps.clear();
                self.clients.error = Some(e);
            }
        }
    }

    pub(super) fn shortcut_set(&mut self, r: Result<String, String>) -> iced::Task<Message> {
        self.clients.error = match r {
            Ok(why) if why.is_empty() => None,
            Ok(why) => Some(why),
            Err(e) => Some(e),
        };
        fetch()
    }
}

/// `List`'s JSON read without a bus, for the tests.
#[cfg(test)]
pub fn parse(text: &str) -> Result<Vec<App>, String> {
    serde_json::from_str::<serde_json::Value>(text)
        .and_then(serde_json::from_value)
        .map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use iced::keyboard::{Key, Modifiers, key::Named};

    const LISTED: &str = r#"[
        {"app_id": "dev.vesktop", "app_name": "Vesktop", "running": true, "kept": true, "shortcuts": [
            {"id": "ptt", "description": "Push to talk", "key": "Ctrl+grave"},
            {"id": "call", "description": "Answer a call", "key": ""}]},
        {"app_id": "", "app_name": "", "running": true, "kept": false, "shortcuts": [
            {"id": "x", "description": "", "key": "F13"}]}
    ]"#;

    fn settings() -> Settings {
        let mut s = Settings::default();
        s.shortcuts_listed(parse(LISTED));
        s
    }

    fn rows(s: &Settings) -> Vec<(String, Option<(String, Ink)>)> {
        s.shortcut_columns()[0]
            .iter()
            .filter_map(|e| match e {
                Entry::Setting(set) => match &set.ctl {
                    Control::Buttons { lead, .. } => Some((set.name.clone(), lead.clone())),
                    _ => None,
                },
                _ => None,
            })
            .collect()
    }

    #[test]
    fn lists_programs_and_their_keys() {
        let s = settings();
        let sections: Vec<String> = s.shortcut_columns()[0]
            .iter()
            .filter_map(|e| match e {
                Entry::Section(t) => Some(t.clone()),
                _ => None,
            })
            .collect();
        assert_eq!(
            sections,
            [
                "global shortcuts",
                "vesktop · running",
                "programs without an id · running"
            ]
        );
        let r = rows(&s);
        assert_eq!(r[0], ("push to talk".into(), Some(("ctrl `".into(), Ink::Text))));
        assert_eq!(r[1].1, Some(("unbound".into(), Ink::Subtle)));
        assert_eq!(
            r[2],
            ("forget".into(), None),
            "only a kept program can be forgotten"
        );
        assert_eq!(r[3].0, "x");
        assert_eq!(r.len(), 4);
    }

    #[test]
    fn change_listens_for_a_chord() {
        let mut s = settings();
        let _ = s.shortcut_press(&Op::Shortcut("dev.vesktop".into(), "call".into()), 0);
        assert_eq!(s.clients.listen, Some(("dev.vesktop".into(), "call".into())));
        assert_eq!(rows(&s)[1].1, Some(("press a chord…".into(), Ink::Gold)));
        // a modifier alone keeps listening; a typing key alone is refused
        let _ = s.shortcut_key(&Key::Named(Named::Control), Modifiers::CTRL);
        assert!(s.clients.listen.is_some());
        let _ = s.shortcut_key(&Key::Character("a".into()), Modifiers::empty());
        assert!(s.clients.listen.is_none());
        assert!(s.clients.error.as_deref().unwrap().contains("typing key"));
        // Esc only stops listening
        let _ = s.shortcut_press(&Op::Shortcut("dev.vesktop".into(), "call".into()), 0);
        let _ = s.shortcut_key(&Key::Named(Named::Escape), Modifiers::empty());
        assert!(s.clients.listen.is_none());
        // an answer saying why not shows; an empty one clears it
        let _ = s.shortcut_set(Ok("Ctrl+a is a config bind".into()));
        assert_eq!(s.clients.error.as_deref(), Some("Ctrl+a is a config bind"));
        let _ = s.shortcut_set(Ok(String::new()));
        assert!(s.clients.error.is_none());
        s.shortcuts_listed(Err("Crossroads isn't running".into()));
        assert!(s.clients.apps.is_empty());
    }
}
