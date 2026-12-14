//! The bar's capture dot (board CaptureMarks): who sees the screen right now. hecate lists every
//! capture session by client; Crossroads names the app behind each portal cast. The shell's own
//! captures (the share picker's previews, the region selector's grim) are left out.
//!
//! A RemoteDesktop or InputCapture session is a gold mark (ds `.dot.gold`: something controls
//! this PC), listed first: "rustdesk controls keyboard and pointer, sees DP-1".

use hecate_ipc::{CaptureSession, CaptureTarget, Window};

use crate::services::casts;

/// How a mark is stopped.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Stop {
    /// A portal session: Crossroads ends it and tells the app.
    Portal(String),
    /// hecate's sessions of one client.
    Compositor(Vec<u64>),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Mark {
    /// The app ("discord", "obs").
    pub name: String,
    /// What it sees ("DP-1", "kitty: ~/src").
    pub what: String,
    pub stop: Stop,
    /// It controls this PC (gold), rather than only seeing the screen (love).
    pub control: bool,
    /// When it started, Unix seconds (0: unknown; hecate's own sessions carry no start).
    pub since: u64,
}

/// The executable's file name.
fn base(path: &str) -> &str {
    path.rsplit('/').next().unwrap_or(path)
}

fn target_word(t: &CaptureTarget, windows: &[Window]) -> Option<String> {
    Some(match t {
        CaptureTarget::Output { name } => name.clone(),
        CaptureTarget::Region { output } => format!("part of {output}"),
        CaptureTarget::Window { id } => windows
            .iter()
            .find(|w| w.id == *id)
            .map(|w| {
                super::fmt::window_label(
                    w.app_id.as_deref().unwrap_or(""),
                    w.title.as_deref().unwrap_or(""),
                )
            })
            .unwrap_or_else(|| "a window".into()),
        CaptureTarget::Gone => return None,
    })
}

/// The marks, portal casts first. `me` is the shell's pid and `helper` says whether a pid is
/// one of the shell's own capture helpers (`services::capture_helpers`); both are left out. An
/// app the shell started, a screen grabber from the launcher say, is not: it is listed.
pub fn marks(
    sessions: &[CaptureSession],
    casts: &casts::State,
    windows: &[Window],
    me: i32,
    helper: impl Fn(i32) -> bool,
) -> Vec<Mark> {
    let mut out: Vec<Mark> = casts
        .casts
        .iter()
        .map(|c| {
            let sees = c
                .sources
                .iter()
                .map(|s| s.label.as_str())
                .collect::<Vec<_>>()
                .join(", ");
            let what = match &c.control {
                None => sees,
                Some(ctl) => {
                    let mut w = if ctl.capture && ctl.active {
                        format!("has your {}", ctl.devices())
                    } else if ctl.capture {
                        format!("takes {} at a screen edge", ctl.devices())
                    } else {
                        format!("controls {}", ctl.devices())
                    };
                    if !sees.is_empty() {
                        w = format!("{w}, sees {sees}");
                    }
                    if ctl.clipboard {
                        w.push_str(", the clipboard");
                    }
                    w
                }
            };
            Mark {
                name: if c.app_name.is_empty() {
                    "an app".into()
                } else {
                    c.app_name.clone()
                },
                what,
                stop: Stop::Portal(c.session.clone()),
                control: c.control.is_some(),
                since: c.started,
            }
        })
        .collect();
    // what controls this PC first: it is the bar's word
    out.sort_by_key(|m| !m.control);
    let named = casts.status.is_ready();
    // (pid or executable, mark)
    let mut clients: Vec<(String, Mark)> = Vec::new();
    for s in sessions.iter().filter(|s| !s.cursor) {
        let pid = s.client.pid;
        if pid.is_some_and(|p| p == me || helper(p)) {
            continue;
        }
        let exe = s.client.executable.as_deref().map(base).unwrap_or("");
        let crossroads = casts.pid.is_some_and(|p| Some(p as i32) == pid) || exe == "hecate-crossroads";
        if crossroads && named {
            // named above, by app
            continue;
        }
        let Some(what) = target_word(&s.target, windows) else {
            continue;
        };
        let key = pid.map_or_else(|| exe.to_owned(), |p| p.to_string());
        if let Some((_, m)) = clients.iter_mut().find(|(k, _)| *k == key) {
            if let Stop::Compositor(ids) = &mut m.stop {
                ids.push(s.id);
            }
            if !m.what.split(", ").any(|w| w == what) {
                m.what = format!("{}, {what}", m.what);
            }
            continue;
        }
        let name = if crossroads {
            "portal".to_owned()
        } else if exe.is_empty() {
            "an app".to_owned()
        } else {
            exe.to_owned()
        };
        clients.push((
            key,
            Mark {
                name,
                what,
                stop: Stop::Compositor(vec![s.id]),
                control: false,
                since: 0,
            },
        ));
    }
    out.extend(clients.into_iter().map(|(_, m)| m));
    out
}

/// Something controls this PC: the dot is gold.
pub fn gold(marks: &[Mark]) -> bool {
    marks.iter().any(|m| m.control)
}

/// The bar's words: the first app and how many more.
pub fn words(marks: &[Mark]) -> Option<(String, usize)> {
    let first = marks.first()?;
    Some((first.name.clone(), marks.len() - 1))
}

#[cfg(test)]
mod tests {
    use super::*;
    use hecate_ipc::{CaptureProtocol, ClientInfo};

    fn session(id: u64, pid: i32, exe: &str, target: CaptureTarget, cursor: bool) -> CaptureSession {
        CaptureSession {
            id,
            protocol: CaptureProtocol::ExtImageCopyCapture,
            target,
            cursor,
            client: ClientInfo {
                pid: Some(pid),
                executable: Some(format!("/nix/store/x/bin/{exe}")),
                sandboxed: false,
                sandbox_engine: None,
            },
        }
    }

    fn out(name: &str) -> CaptureTarget {
        CaptureTarget::Output { name: name.into() }
    }

    #[test]
    fn portal_casts_are_named_by_app_and_the_shell_is_left_out() {
        let casts = casts::State {
            status: crate::services::Status::Ready,
            casts: vec![casts::Cast {
                session: "/s/1".into(),
                app_id: "com.discordapp.Discord".into(),
                app_name: "discord".into(),
                sources: vec![casts::Source {
                    label: "DP-1".into(),
                    output: Some("DP-1".into()),
                    window: None,
                }],
                control: None,
                started: 0,
            }],
            pid: Some(50),
        };
        let sessions = vec![
            session(1, 50, "hecate-crossroads", out("DP-1"), false),
            session(2, 50, "hecate-crossroads", out("DP-1"), true),
            session(3, 10, "hecate-shell", out("DP-1"), false),
            session(4, 11, "grim", out("DP-1"), false),
            session(5, 70, "obs", out("DP-1"), false),
            session(6, 70, "obs", out("HDMI-A-1"), false),
            session(7, 71, "wf-recorder", CaptureTarget::Gone, false),
        ];
        let m = marks(&sessions, &casts, &[], 10, |p| p == 11);
        assert_eq!(m.len(), 2);
        assert_eq!(m[0].name, "discord");
        assert_eq!(m[0].what, "DP-1");
        assert_eq!(m[0].stop, Stop::Portal("/s/1".into()));
        assert_eq!(m[1].name, "obs");
        assert_eq!(m[1].what, "DP-1, HDMI-A-1");
        assert_eq!(m[1].stop, Stop::Compositor(vec![5, 6]));
        assert_eq!(words(&m), Some(("discord".into(), 1)));
    }

    #[test]
    fn an_app_the_shell_started_is_listed_but_its_own_helpers_are_not() {
        // pid 10 is the shell; the launcher started pid 72 (a screen grabber), Memento is 80
        let sessions = vec![
            session(1, 72, "wf-recorder", out("DP-1"), false),
            session(2, 80, "hecate-memento", out("DP-1"), false),
            session(3, 10, "hecate-shell", out("DP-1"), false),
        ];
        let m = marks(&sessions, &casts::State::default(), &[], 10, |p| p == 80);
        assert_eq!(m.len(), 1, "{m:?}");
        assert_eq!(m[0].name, "wf-recorder");
        assert_eq!(m[0].what, "DP-1");
    }

    #[test]
    fn without_crossroads_on_the_bus_its_casts_still_show() {
        let sessions = vec![session(1, 50, "hecate-crossroads", out("DP-1"), false)];
        let m = marks(&sessions, &casts::State::default(), &[], 10, |_| false);
        assert_eq!(m.len(), 1);
        assert_eq!(m[0].name, "portal");
        assert!(words(&[]).is_none());
    }

    #[test]
    fn remote_control_is_gold_and_first() {
        let cast = |session: &str, name: &str, control: Option<casts::Control>, sees: &[&str]| casts::Cast {
            session: session.into(),
            app_id: String::new(),
            app_name: name.into(),
            sources: sees
                .iter()
                .map(|s| casts::Source {
                    label: (*s).into(),
                    output: Some((*s).into()),
                    window: None,
                })
                .collect(),
            control,
            started: 0,
        };
        let state = casts::State {
            status: crate::services::Status::Ready,
            casts: vec![
                cast("/s/1", "discord", None, &["DP-1"]),
                cast(
                    "/s/2",
                    "rustdesk",
                    Some(casts::Control {
                        keyboard: true,
                        pointer: true,
                        ..Default::default()
                    }),
                    &["DP-1"],
                ),
                cast(
                    "/s/3",
                    "deskflow",
                    Some(casts::Control {
                        capture: true,
                        keyboard: true,
                        pointer: true,
                        active: true,
                        ..Default::default()
                    }),
                    &[],
                ),
            ],
            pid: Some(50),
        };
        let m = marks(&[], &state, &[], 10, |_| false);
        assert_eq!(m[0].name, "rustdesk");
        assert_eq!(m[0].what, "controls keyboard and pointer, sees DP-1");
        assert!(m[0].control);
        assert_eq!(m[1].what, "has your keyboard and pointer");
        assert_eq!(m[2].name, "discord");
        assert!(!m[2].control);
        assert!(gold(&m));
        assert!(!gold(&m[2..]));
        let parsed = casts::parse(
            r#"[{"session": "/s/2", "app_name": "rustdesk", "sources": [],
                "control": {"kind": "desktop", "keyboard": true, "pointer": false, "touch": true}}]"#,
        );
        let c = parsed[0].control.clone().unwrap();
        assert_eq!(c.devices(), "keyboard and touch");
        assert!(!c.capture);
    }
}
