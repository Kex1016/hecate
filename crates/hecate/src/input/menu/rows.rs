//! What the window menu lists, and the key that does the same as each row.

use smithay::desktop::Window;

use crate::config::action::{Action, WorkspaceRef};
use crate::render::label;
use crate::state::Hecate;
use crate::wm::window::Maximized;
use crate::wm::{WindowExt, Workspace};

/// What a row does.
#[derive(Debug, Clone, PartialEq)]
pub enum What {
    Do(Action),
    /// Move the window to the workspace with this id.
    Workspace(u64),
    /// Open a box of rows beside the menu.
    Open(Sub),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Sub {
    Workspaces,
    Monitors,
}

/// What a row ends with.
#[derive(Debug, Clone, PartialEq)]
pub enum End {
    Nothing,
    /// The key bound to the same thing.
    Key(String),
    /// It is on.
    Check,
    /// It opens something.
    More,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Row {
    pub text: String,
    /// None: only to be read.
    pub what: Option<What>,
    pub end: End,
    /// A rule above it.
    pub ruled: bool,
    /// In love: it takes the window away.
    pub love: bool,
}

impl Row {
    fn new(text: &str, what: What, end: End) -> Row {
        Row {
            text: text.to_owned(),
            what: Some(what),
            end,
            ruled: false,
            love: false,
        }
    }

    fn ruled(self) -> Row {
        Row { ruled: true, ..self }
    }

    #[cfg(test)]
    pub fn describe(&self) -> String {
        let end = match &self.end {
            End::Nothing => String::new(),
            End::Key(k) => format!(" [{k}]"),
            End::Check => " ✓".into(),
            End::More => " ›".into(),
        };
        format!("{}{end}", self.text)
    }
}

/// A bind the way the help shows it: a letter as its key is marked, "Mod+S".
fn key_label(bind: &str) -> String {
    let (mods, key) = match bind.rsplit_once('+') {
        Some((mods, key)) => (format!("{mods}+"), key),
        None => (String::new(), bind),
    };
    let key = key.replace('_', " ");
    let mut letters = key.chars();
    let first = letters.next().map(|c| c.to_ascii_uppercase());
    format!("{mods}{}{}", first.unwrap_or_default(), letters.as_str())
}

impl Hecate {
    /// The key for the first action `is` says yes to; the shortest of several.
    fn key_for(&self, is: impl Fn(&Action) -> bool) -> End {
        let keys = self
            .binds
            .iter()
            .filter(|b| b.value.action.as_ref().is_some_and(&is));
        let keys = keys.map(|b| key_label(&b.combo.to_string()));
        keys.min_by_key(|k| k.chars().count())
            .map_or(End::Nothing, End::Key)
    }

    /// The menu of `window`.
    pub(super) fn menu_rows(&self, window: &Window) -> Vec<Row> {
        let (maximized, fullscreen, top, everywhere) = {
            let d = window.data();
            (
                d.maximized == Maximized::Both,
                d.fullscreen,
                d.always_on_top,
                d.omnipresent,
            )
        };
        let does = |text: &str, action: Action, on: bool| {
            let end = if on {
                End::Check
            } else {
                self.key_for(|a| *a == action)
            };
            Row::new(text, What::Do(action), end)
        };
        let opens = |text: &str, sub: Sub| Row::new(text, What::Open(sub), End::More);
        let mut rows = vec![
            does("minimise", Action::Minimize, false),
            does("maximise", Action::ToggleMaximize, maximized),
            does("fullscreen", Action::ToggleFullscreen, fullscreen),
            does("always on top", Action::ToggleAlwaysOnTop, top),
            does("on every workspace", Action::ToggleOmnipresent, everywhere),
            opens("move to workspace", Sub::Workspaces).ruled(),
        ];
        if !self.beside_rows(window, Sub::Monitors).is_empty() {
            rows.push(opens("move to monitor", Sub::Monitors));
        }
        // The picker has nothing for a window that fills the screen.
        if self.config.snapping.layouts && !fullscreen {
            rows.push(Row::new("snap", What::Do(Action::SnapPicker), End::More));
        }
        rows.push(Row {
            love: true,
            ..does("close", Action::Close, false).ruled()
        });
        rows
    }

    /// What a row of `window`'s menu opens beside it.
    pub(super) fn beside_rows(&self, window: &Window, sub: Sub) -> Vec<Row> {
        let Some(output) = self.wm.output_for_window(window) else {
            return Vec::new();
        };
        match sub {
            Sub::Workspaces => {
                let here = window.data().workspace;
                let spaces = self.wm.workspaces_for(output).into_iter().enumerate();
                spaces.map(|(i, ws)| self.workspace_row(i, ws, here)).collect()
            }
            Sub::Monitors => {
                let others = self
                    .wm
                    .outputs()
                    .filter(|o| *o != output && !self.wm.barred.contains(o));
                let row = |o: &smithay::output::Output| {
                    let key = self.key_for(|a| {
                        matches!(a, Action::MoveToOutput(r)
                            if self.wm.resolve_output(output, &r.0).as_ref() == Some(o))
                    });
                    let to = crate::config::action::OutputRef(o.name());
                    let model = o.physical_properties().model;
                    let text = match model.trim() {
                        "" | "Unknown" => o.name(),
                        model => format!("{}  {model}", o.name()),
                    };
                    Row::new(&text, What::Do(Action::MoveToOutput(to)), key)
                };
                others.map(row).collect()
            }
        }
    }

    /// A workspace by its place `i`, its name and what is on it. The one the window is on (`here`)
    /// is there to be read.
    fn workspace_row(&self, i: usize, ws: &Workspace, here: u64) -> Row {
        let mut apps: Vec<String> = Vec::new();
        for w in ws.windows.iter().chain(&ws.minimized) {
            let name = label::app_name(&w.app_id());
            if !name.is_empty() && !w.data().rules.skip_taskbar && !apps.contains(&name) {
                apps.push(name);
            }
        }
        let label = self.wm.workspace_label(ws.id);
        let text = format!("{label}  {}", apps.join(", "));
        let key = self.key_for(|a| match a {
            Action::MoveToWorkspace(WorkspaceRef::Index(n)) => *n as usize == i + 1,
            Action::MoveToWorkspace(WorkspaceRef::Named(n)) => ws.name.as_ref() == Some(n),
            _ => false,
        });
        let row = Row::new(text.trim_end(), What::Workspace(ws.id), key);
        if ws.id == here {
            return Row {
                what: None,
                end: End::Nothing,
                ..row
            };
        }
        row
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_read_as_they_are_marked() {
        assert_eq!(key_label("Mod+f"), "Mod+F");
        assert_eq!(key_label("Mod+Alt+space"), "Mod+Alt+Space");
        assert_eq!(key_label("Mod+Page_Down"), "Mod+Page Down");
        assert_eq!(key_label("F11"), "F11");
    }
}
