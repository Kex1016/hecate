//! What is worth telling the desktop about a tab nobody is looking at, and what its "show"
//! does. The sending is in [`crate::shell::notify`].

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use haiiro_iced::iced::{Task, window};
use hecate_seance::widget::{CommandState, Event};

use super::{App, Message};
use crate::shell::notify::{self, Toast};
use crate::tabs::{Tab, under};

impl App {
    /// Sends the notice this event is worth, if any. The tab has heard it already.
    pub(super) fn notify(&mut self, id: u64, event: &Event) {
        if self.sees(id) {
            return;
        }
        let Some(toast) = self.toast(id, event) else {
            return;
        };
        if let Some(post) = &mut self.post {
            post.send(toast, Instant::now());
        }
    }

    fn toast(&self, id: u64, event: &Event) -> Option<Toast> {
        let (window, at) = self.find(id)?;
        let tab = self.windows.get(&window)?.tabs.get(at)?;
        let long = |ran: Duration| self.config.toast && ran.as_secs() >= self.config.toast_after;
        let home = &self.dirs.home;
        match event {
            Event::Command(command) if command.state != CommandState::Running => {
                long(command.took).then(|| {
                    Toast::command(
                        id,
                        at + 1,
                        &command.text,
                        command.state.failed(),
                        command.took,
                        &place(tab, home),
                    )
                })
            }
            // the program a tab was opened for, when the tab stays to be read
            Event::Exit(_) if tab.is_command() => {
                let ended = tab.ended?;
                let stays = !ended.closes(true, tab.start.hold);
                (stays && long(ended.ran)).then(|| {
                    let failed = ended.status() != 0;
                    let words = tab.start.words();
                    Toast::command(id, at + 1, &words, failed, ended.ran, &place(tab, home))
                })
            }
            Event::Notice(said) if self.config.notifications => Some(Toast::program(
                id,
                at + 1,
                &tab.name(home).long,
                &said.title,
                &said.body,
            )),
            _ => None,
        }
    }

    /// "show": the tab comes to the front, and its window gets the keys.
    pub(super) fn show_tab(&mut self, id: u64) -> Task<Message> {
        let Some((window, at)) = self.find(id) else {
            return Task::none();
        };
        let shown = self.show(window, at);
        // another window can be called the same, so this one is marked while hecate is asked
        let mark = notify::mark(self.id());
        if let Some(win) = self.windows.get_mut(&window) {
            win.raising = Some(mark.clone());
        }
        let raise = Task::future(async move {
            if let Some(socket) = std::env::var_os(hecate_ipc::SOCKET_ENV) {
                let (socket, wanted) = (PathBuf::from(socket), mark.clone());
                let ask = move || notify::raise(&socket, std::process::id(), &wanted);
                let _ = tokio::task::spawn_blocking(ask).await;
            }
            Message::Raised(window, mark)
        });
        Task::batch([shown, window::gain_focus(window), raise])
    }
}

/// The folder a notice names, with the machine where it is another one.
fn place(tab: &Tab, home: &Path) -> String {
    match tab.said.folder.as_ref() {
        Some(said) if said.host.is_some() => {
            let host = said.host.as_deref().unwrap_or_default();
            format!("{host}:{}", said.path.display())
        }
        _ => tab.folder().map(|path| under(home, &path)).unwrap_or_default(),
    }
}
