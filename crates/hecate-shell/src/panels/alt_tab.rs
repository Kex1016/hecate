//! `altTab`: the Alt+Tab switcher is hecate's own (N8), so the native side has nothing to draw.
//! What it does is keep the shell's binds working. `nix/shell-binds.nix` binds Alt+Tab,
//! Alt+Shift+Tab, Alt+Escape and the Alt releases to `signal`s for the QML switcher, and those
//! binds override hecate's base binds. While `altTab` is listed the QML switcher is unloaded, so
//! this takes the signals and runs hecate's `alt_tab_*` actions instead. Unlisted, the QML
//! switcher answers them again: the switch works both ways.
//!
//! The actions go out one at a time, in order. A quick Alt+Tab can release Alt before hecate
//! has seen `alt_tab_next`; hecate then opens without a held modifier and waits, and the
//! `alt_tab_commit` from the release, sent after it, switches. When hecate saw Alt held, it
//! switches on the release itself and that commit finds nothing open.

use std::collections::VecDeque;

use iced::{Element, Task};

use crate::core::panel::{Ctx, Event, Panel};
use crate::core::surfaces::SurfaceKey;
use crate::ipc::compositor;

/// hecate's action for one of the shell binds' signals.
pub fn action_for(signal: &str) -> Option<&'static str> {
    Some(match signal {
        "alt-tab-next" => "alt_tab_next",
        "alt-tab-prev" => "alt_tab_prev",
        "alt-tab-cancel" => "alt_tab_cancel",
        "alt-tab-commit" => "alt_tab_commit",
        _ => return None,
    })
}

#[derive(Debug, Clone)]
pub enum Message {
    /// The action in flight was answered (or failed).
    Sent(Result<(), String>),
}

#[derive(Default)]
pub struct AltTab {
    /// Actions waiting for the one in flight.
    queue: VecDeque<&'static str>,
    busy: bool,
}

impl AltTab {
    /// Queue `action`. Returns it when nothing is in flight, to send now.
    pub fn push(&mut self, action: &'static str) -> Option<&'static str> {
        if self.busy {
            self.queue.push_back(action);
            None
        } else {
            self.busy = true;
            Some(action)
        }
    }

    /// The action in flight was answered: the next one to send, if any.
    pub fn sent(&mut self) -> Option<&'static str> {
        let next = self.queue.pop_front();
        self.busy = next.is_some();
        next
    }

    fn send(action: Option<&'static str>) -> Task<Message> {
        match action {
            Some(a) => Task::perform(compositor::action(serde_json::json!(a)), Message::Sent),
            None => Task::none(),
        }
    }
}

impl Panel for AltTab {
    type Message = Message;

    fn name(&self) -> &'static str {
        "altTab"
    }

    fn view<'a>(&'a self, _: &SurfaceKey, _: &'a Ctx) -> Element<'a, Message> {
        iced::widget::text("").into()
    }

    fn update(&mut self, message: Message, _: &Ctx) -> Task<Message> {
        let Message::Sent(result) = message;
        if let Err(e) = result {
            tracing::warn!("altTab: hecate: {e}");
        }
        Self::send(self.sent())
    }

    fn event(&mut self, event: &Event, _: &Ctx) -> Task<Message> {
        match event {
            Event::Enabled(_) => {
                // Answers to what was in flight are dropped while off.
                *self = AltTab::default();
                Task::none()
            }
            Event::Compositor(e) => match &**e {
                hecate_ipc::Event::Signal { name } => match action_for(name) {
                    Some(a) => Self::send(self.push(a)),
                    None => Task::none(),
                },
                _ => Task::none(),
            },
            _ => Task::none(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_shell_binds_signals_map_to_hecates_actions() {
        assert_eq!(action_for("alt-tab-next"), Some("alt_tab_next"));
        assert_eq!(action_for("alt-tab-prev"), Some("alt_tab_prev"));
        assert_eq!(action_for("alt-tab-cancel"), Some("alt_tab_cancel"));
        assert_eq!(action_for("alt-tab-commit"), Some("alt_tab_commit"));
        assert_eq!(action_for("probe"), None);
    }

    #[test]
    fn every_signal_the_binds_send_is_forwarded() {
        let binds = include_str!("../../../../nix/shell-binds.nix");
        let mut found = 0;
        for line in binds.lines() {
            if let Some(i) = line.find("\"alt-tab-") {
                let name = &line[i + 1..];
                let name = &name[..name.find('"').unwrap()];
                assert!(action_for(name).is_some(), "{name} has no action");
                found += 1;
            }
        }
        assert_eq!(
            found, 5,
            "Alt+Tab, Alt+Shift+Tab, Alt+Escape and the two Alt releases"
        );
    }

    #[test]
    fn actions_go_out_one_at_a_time_in_order() {
        let mut t = AltTab::default();
        // A quick tap: the release's commit must not overtake the open.
        assert_eq!(t.push("alt_tab_next"), Some("alt_tab_next"));
        assert_eq!(t.push("alt_tab_commit"), None);
        assert_eq!(t.push("alt_tab_next"), None);
        assert_eq!(t.sent(), Some("alt_tab_commit"));
        assert_eq!(t.sent(), Some("alt_tab_next"));
        assert_eq!(t.sent(), None);
        // Idle again: the next one goes straight out.
        assert_eq!(t.push("alt_tab_cancel"), Some("alt_tab_cancel"));
    }

    #[test]
    fn it_is_listed_in_the_per_panel_switch() {
        assert!(crate::core::panels::known("altTab"));
        assert!(crate::panels::all().iter().any(|p| p.name() == "altTab"));
    }
}
