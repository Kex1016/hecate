//! The bar's capture dot (board CaptureMarks): who sees the screen right now. hecate lists every
//! capture session by client; Crossroads names the app behind each portal cast. The shell's own
//! captures (the share picker's previews, the region selector's grim) are left out.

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

/// The marks, portal casts first. `me` is the shell's pid and `parent` a pid's parent (from
/// `/proc`), so helpers the shell started are left out too.
pub fn marks(
    sessions: &[CaptureSession],
    casts: &casts::State,
    windows: &[Window],
    me: i32,
    parent: impl Fn(i32) -> Option<i32>,
) -> Vec<Mark> {
    let mut out: Vec<Mark> = casts
        .casts
        .iter()
        .map(|c| Mark {
            name: if c.app_name.is_empty() {
                "an app".into()
            } else {
                c.app_name.clone()
            },
            what: c
                .sources
                .iter()
                .map(|s| s.label.as_str())
                .collect::<Vec<_>>()
                .join(", "),
            stop: Stop::Portal(c.session.clone()),
        })
        .collect();
    let named = casts.status.is_ready();
    // (pid or executable, mark)
    let mut clients: Vec<(String, Mark)> = Vec::new();
    for s in sessions.iter().filter(|s| !s.cursor) {
        let pid = s.client.pid;
        if pid.is_some_and(|p| p == me || parent(p) == Some(me)) {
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
            },
        ));
    }
    out.extend(clients.into_iter().map(|(_, m)| m));
    out
}

/// A pid's parent, from `/proc/<pid>/stat`.
pub fn parent_pid(pid: i32) -> Option<i32> {
    let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
    // the name is in parentheses and may hold spaces: the fields start after the last ')'
    stat.rsplit_once(')')?.1.split_whitespace().nth(1)?.parse().ok()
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
        let m = marks(&sessions, &casts, &[], 10, |p| (p == 11).then_some(10));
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
    fn without_crossroads_on_the_bus_its_casts_still_show() {
        let sessions = vec![session(1, 50, "hecate-crossroads", out("DP-1"), false)];
        let m = marks(&sessions, &casts::State::default(), &[], 10, |_| None);
        assert_eq!(m.len(), 1);
        assert_eq!(m[0].name, "portal");
        assert!(words(&[]).is_none());
    }

    #[test]
    fn reads_the_parent_pid() {
        let me = std::process::id() as i32;
        assert!(parent_pid(me).is_some_and(|p| p > 0));
        assert_eq!(parent_pid(-1), None);
    }
}
