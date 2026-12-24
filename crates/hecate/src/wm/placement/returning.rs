//! The windows that were open when the last session ended.
//!
//! hecate only notes them, and puts them back where they were. Opening the apps again is up to the
//! shell, which asks for the list once, right after the login.

use std::time::{Duration, Instant};

use smithay::desktop::Window;
use smithay::output::Output;

use super::memory::{Last, OpenWindow, WindowState, title_hash};
use super::{opening, sandbox_app_id};
use crate::config::WorkspaceKind;
use crate::state::State;
use crate::wm::{WindowExt, Wm, Workspace};

/// How long after the start the shell may ask, and windows go back to where they were.
const RETURN: Duration = Duration::from_secs(120);
/// At a shutdown every app is told to quit before hecate is, or with it. Windows that closed this
/// shortly before the end were still open.
const LEAVING: Duration = Duration::from_secs(15);
/// The shell closes the windows itself before it logs out.
const LOGOUT: Duration = Duration::from_secs(2);
/// A session that lasts this long isn't brought down by the apps it opened.
const SETTLED: Duration = Duration::from_secs(30);

#[derive(Debug)]
pub struct Returning {
    /// Open when the last session ended, and not here yet.
    waiting: Vec<OpenWindow>,
    started: Instant,
    asked: Option<Instant>,
    /// Open now, by `WindowData::id`.
    open: Vec<(u64, OpenWindow)>,
    /// Closed lately, and when.
    closed: Vec<(Instant, OpenWindow)>,
    /// `auto` workspaces come and go, so each one from last time gets one here: the output's name,
    /// its index then, and its id now.
    workspaces: Vec<(String, usize, u64)>,
}

impl Default for Returning {
    fn default() -> Self {
        Self::new(&mut Last::default())
    }
}

impl Returning {
    /// Start over from what the last session left.
    pub fn new(last: &mut Last) -> Self {
        let mut waiting = std::mem::take(&mut last.windows);
        if std::mem::take(&mut last.reopening) {
            tracing::warn!("the last session ended while apps were reopening: not opening them again");
            waiting.clear();
        }
        // Still what was open last, until this session has gone on for a while.
        last.windows = waiting.clone();
        Returning {
            waiting,
            started: Instant::now(),
            asked: None,
            open: Vec::new(),
            closed: Vec::new(),
            workspaces: Vec::new(),
        }
    }

    /// Where a new window was, when it is one of those that come back.
    pub(super) fn claim(
        &mut self,
        app_id: &str,
        sandbox_app_id: Option<String>,
        title: &str,
    ) -> Option<WindowState> {
        self.asked?;
        let of_app =
            |w: &OpenWindow| w.app_id == app_id && w.sandbox_app_id.as_deref() == sandbox_app_id.as_deref();
        let titled = self.waiting.iter().position(|w| of_app(w) && w.title == title);
        let i = titled.or_else(|| self.waiting.iter().position(of_app))?;
        Some(self.waiting.remove(i).state)
    }

    /// The workspace on `output` for what was in the one at 1-based `index`.
    pub(super) fn workspace(&mut self, wm: &mut Wm, output: &Output, index: usize) -> Option<u64> {
        if wm.kind == WorkspaceKind::Fixed {
            return wm.workspace_at_index(output, index);
        }
        let group = wm.group_of_output(output);
        let name = group.clone().unwrap_or_default();
        let ids = wm.group_ids(group.as_deref());
        self.workspaces
            .retain(|(n, _, id)| *n != name || ids.contains(id));
        let mine = self.workspaces.iter().filter(|(n, ..)| *n == name);
        if let Some((.., id)) = mine.clone().find(|(_, i, _)| *i == index) {
            return Some(*id);
        }
        // A new one: before those that came after it last time, else the empty one at the end.
        let after = mine.filter(|(_, i, _)| *i > index).min_by_key(|(_, i, _)| *i);
        let id = match after {
            Some((.., next)) => {
                let at = wm.workspaces.iter().position(|w| w.id == *next)?;
                let ws = Workspace::new(None, group);
                let id = ws.id;
                wm.workspaces.insert(at, ws);
                id
            }
            None => *ids.last()?,
        };
        self.workspaces.push((name, index, id));
        Some(id)
    }
}

impl State {
    /// The windows open when the last session ended, for the shell to open their apps again. Only
    /// once, and only right after the start: a shell that starts anew must not open them twice.
    pub(crate) fn last_session(&mut self) -> Vec<hecate_ipc::LastWindow> {
        let returning = &mut self.hecate.window_memory.returning;
        if returning.asked.is_some() || returning.started.elapsed() > RETURN {
            return Vec::new();
        }
        returning.asked = Some(Instant::now());
        let windows = returning.waiting.iter().map(|w| hecate_ipc::LastWindow {
            app_id: w.app_id.clone(),
            sandbox_app_id: w.sandbox_app_id.clone(),
        });
        let windows: Vec<_> = windows.collect();
        self.hecate.window_memory.memory.last.reopening = !windows.is_empty();
        self.save_window_memory();
        windows
    }

    /// The user logs out: what they closed before that stays closed.
    pub(crate) fn note_logout(&mut self) {
        let returning = &mut self.hecate.window_memory.returning;
        returning.closed.retain(|(at, _)| at.elapsed() < LOGOUT);
    }

    pub(super) fn note_open_windows(&mut self) {
        let windows = self.hecate.wm.all_workspace_windows();
        let open = windows.iter().filter_map(|w| self.open_window(w)).collect();
        let memory = &mut self.hecate.window_memory;
        let returning = &mut memory.returning;
        let before = std::mem::replace(&mut returning.open, open);
        let now = Instant::now();
        for (id, window) in before {
            if !returning.open.iter().any(|(i, _)| *i == id) {
                returning.closed.push((now, window));
            }
        }
        // While more of them go, it may be the shutdown.
        if returning
            .closed
            .last()
            .is_none_or(|(at, _)| at.elapsed() > LEAVING)
        {
            returning.closed.clear();
        }
        if returning.started.elapsed() > RETURN {
            returning.waiting.clear();
        }
        if returning.asked.is_some_and(|at| at.elapsed() > SETTLED) {
            memory.memory.last.reopening = false;
        }
        let open = returning.open.iter().map(|(_, w)| w);
        let all = open
            .chain(returning.closed.iter().map(|(_, w)| w))
            .chain(&returning.waiting);
        memory.memory.set_last(all.cloned().collect());
    }

    fn open_window(&self, window: &Window) -> Option<(u64, OpenWindow)> {
        if window.toplevel_surface().parent().is_some() {
            return None;
        }
        let app_id = window.app_id();
        if app_id.is_empty() || window.data().rules.skip_taskbar {
            return None;
        }
        let (state, _) = self.window_state(window)?;
        let title = opening(window).as_ref().map(|o| o.title.clone());
        Some((
            window.wid(),
            OpenWindow {
                app_id,
                sandbox_app_id: sandbox_app_id(window),
                title: title.unwrap_or_else(|| title_hash("")),
                state,
            },
        ))
    }

    #[cfg(test)]
    pub(crate) fn pass_time(&mut self, time: Duration) {
        let r = &mut self.hecate.window_memory.returning;
        r.started -= time;
        r.asked = r.asked.map(|t| t - time);
        r.closed.iter_mut().for_each(|(at, _)| *at -= time);
    }
}
