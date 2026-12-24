//! Links: letters on them, where they go, and opening them.

use haiiro_iced::iced::Task;

use super::*;

impl Links_ {
    /// Which link is asked about, as [`Own::Shown`] says it.
    pub(super) fn part(&self) -> Option<Part> {
        Some((self.picks, self.picked?))
    }
}

impl Hand {
    pub(super) fn find_links(&mut self, term: &Term) -> Task<Message> {
        let scroll = match self.mode {
            Mode::Links => return Task::none(),
            Mode::Prompt => false,
            _ => true,
        };
        let id = self.open_links(scroll);
        self.tell(term, move |r, core| r.links(core, id));
        Task::none()
    }

    pub(super) fn open_links(&mut self, scroll: bool) -> u64 {
        let id = self.id();
        self.mode = Mode::Links;
        self.links = Some(Links_ {
            id,
            links: Vec::new(),
            labels: Vec::new(),
            ready: false,
            typed: String::new(),
            picked: None,
            picks: 0,
            scroll,
        });
        self.arm.ask();
        id
    }

    pub(super) fn end_links(&mut self, term: &Term) {
        let scroll = self.links.take().is_some_and(|l| l.scroll);
        if scroll {
            self.mode = Mode::Scroll { wheel: false };
            self.tell(term, Reader::unlabel);
        } else {
            self.end_modes(term);
        }
    }

    /// Where paths on the screen start from: the folder of the shell, when it is on this machine.
    pub(super) fn base(&self, term: &Term) -> Option<PathBuf> {
        match &self.folder {
            Some(Folder { host: Some(_), .. }) => None,
            Some(Folder { path, .. }) => Some(path.clone()),
            None => {
                let front = term.front()?;
                let through = through(&front.name);
                let folder = std::fs::read_link(format!("/proc/{}/cwd", front.pid)).ok();
                folder.filter(|_| !through)
            }
        }
    }

    /// Looks which of the paths are there.
    pub(super) fn check(
        &self,
        term: &Term,
        links: Vec<Link>,
        then: impl Fn(Labels) -> Own + Send + 'static,
    ) -> Task<Message> {
        let base = self.base(term);
        away(
            move || {
                let (tell, told) = std::sync::mpsc::channel();
                let sure: Vec<Link> = links.iter().filter(|l| !l.guess).cloned().collect();
                std::thread::spawn(move || {
                    let _ = tell.send(links::check(links, base.as_deref()));
                });
                Labels(told.recv_timeout(LOOK_UP).unwrap_or_else(|_| {
                    let sure = sure.into_iter().filter(|l| matches!(l.target, Target::Web(_)));
                    sure.collect()
                }))
            },
            then,
        )
    }

    pub(super) fn got_links(&mut self, term: &Term, links: Vec<Link>) -> Task<Message> {
        let Some(state) = &mut self.links else {
            return Task::none();
        };
        state.labels = links::labels(links.len());
        state.links = links;
        state.ready = true;
        if state.links.is_empty() {
            self.end_links(term);
            return self.say("LINK", "no links in view", false);
        }
        let labelled = state
            .links
            .iter()
            .cloned()
            .zip(state.labels.iter().cloned())
            .collect();
        self.tell(term, move |r, core| r.label(core, labelled));
        self.pick(term)
    }

    /// Sees what the letters typed so far name.
    pub(super) fn pick(&mut self, term: &Term) -> Task<Message> {
        let Some(state) = self.links.as_mut().filter(|s| s.ready && s.picked.is_none()) else {
            return Task::none();
        };
        state.picked = state.labels.iter().position(|l| *l == state.typed);
        if state.picked.is_none() && !state.labels.iter().any(|l| l.starts_with(&state.typed)) {
            state.typed.clear();
        }
        state.picks += usize::from(state.picked.is_some());
        let (typed, picked) = (state.typed.clone(), state.picked);
        if picked.is_some() {
            self.arm.ask();
        }
        self.tell(term, move |r, core| r.pick(core, typed, picked));
        Task::none()
    }

    pub(super) fn picked(&self) -> Option<&Link> {
        let state = self.links.as_ref()?;
        state.links.get(state.picked?)
    }

    pub(super) fn link_key(&mut self, term: &Term, key: &KeyPress, fresh: bool) -> Task<Message> {
        let id = self.links.as_ref().map_or(0, |l| l.id);
        let picked = self.picked().is_some();
        if key.is_modifier() {
            return Task::none();
        }
        match &key.key {
            Key::Named(Named::Escape) => self.end_links(term),
            Key::Named(Named::Enter) if fresh && (!picked || !self.holds() || self.arm.waited()) => {
                return self.follow(term, id, true);
            }
            Key::Named(Named::Enter) => return self.no_answer(id),
            Key::Named(Named::Backspace) => {
                if let Some(state) = &mut self.links {
                    state.picked = None;
                    state.typed.pop();
                }
                return self.pick(term);
            }
            Key::Named(Named::ArrowDown | Named::ArrowRight) => return self.pick_next(term, true),
            Key::Named(Named::ArrowUp | Named::ArrowLeft) => return self.pick_next(term, false),
            _ => {
                if key.mods.control() || key.mods.alt() || key.mods.logo() || !fresh {
                    return Task::none();
                }
                let Some(letter) = key.text.as_deref().and_then(|t| t.chars().next()) else {
                    return Task::none();
                };
                if letter == 'y' {
                    return self.follow(term, id, false);
                }
                if picked {
                    return self.no_answer(id);
                }
                if let Some(state) = &mut self.links {
                    state.typed.push(letter);
                }
                return self.pick(term);
            }
        }
        Task::none()
    }

    /// Opens the link that was picked, or copies its address.
    pub(super) fn follow(&mut self, term: &Term, id: u64, open: bool) -> Task<Message> {
        if self.links.as_ref().is_none_or(|l| l.id != id) {
            return Task::none();
        }
        let Some(link) = self.picked().cloned() else {
            return Task::none();
        };
        if !open {
            self.end_links(term);
            return Task::batch([
                clipboard::write(link.target.address()),
                self.say("COPY", "the address is on the clipboard", false),
            ]);
        }
        // nothing is opened that wasn't seen whole first
        let seen = self.arm.was_drawn() && view::fits(&term.frame(), &link);
        if !seen || !link.target.opens() || link.tricks && !self.arm.waited() {
            return Task::none();
        }
        self.end_links(term);
        self.open(link.target)
    }

    pub(super) fn open(&mut self, target: Target) -> Task<Message> {
        let what = match target {
            Target::Web(url) => url.into(),
            Target::File { path, line, column } => match links::opens(&path, line) {
                Opens::Editor => return Task::done(Message::Host(Host::Edit { path, line, column })),
                Opens::Desktop => path.into_os_string(),
            },
            Target::Other(_) => return Task::none(),
        };
        match desk::open(&what) {
            Ok(()) => Task::none(),
            Err(why) => self.say("LINK", why, true),
        }
    }

    /// The pointer is on something with ctrl held: shows where it would go.
    pub(super) fn hover(&mut self, term: &Term) {
        self.hover = None;
        let program = self.mode == Mode::Prompt && term.frame().mouse;
        if !self.ctrl || program || self.mode == Mode::Links || self.drag.is_some() || self.menu.is_some() {
            return;
        }
        if let Some(spot) = self.spot {
            self.look_under(term, spot, Why::Hover);
        }
    }

    pub(super) fn look_under(&mut self, term: &Term, spot: Spot, why: Why) {
        let id = self.id();
        self.under = Some((id, why));
        self.tell(term, move |r, core| r.under(core, id, spot));
    }

    pub(super) fn got_under(&mut self, term: &Term, id: u64, mut links: Vec<Link>) -> Task<Message> {
        let Some((_, why)) = self.under.take_if(|(n, _)| *n == id) else {
            return Task::none();
        };
        let link = if links.is_empty() {
            None
        } else {
            Some(links.swap_remove(0))
        };
        match why {
            Why::Hover => {
                self.hover = link.filter(|_| self.ctrl);
                self.aimed = (id, false);
            }
            Why::Menu => {
                if let Some(menu) = self.menu.as_mut().filter(|m| m.id == id) {
                    menu.link = link.filter(|l| l.target.opens() && !l.tricks);
                    menu.waits -= 1;
                }
            }
            Why::Open => {
                let Some(link) = link else { return Task::none() };
                if self.asks() || self.mode == Mode::Links {
                    return Task::none();
                }
                self.hover = None;
                let aimed =
                    self.aim.take().is_some_and(|t| t == link.target) && view::fits(&term.frame(), &link);
                if aimed && link.target.opens() && !link.tricks {
                    return self.open(link.target);
                }
                // It says one place and goes to another, or it only can be copied, or a program put it there
                // under the button: that is shown first.
                self.open_links(self.mode != Mode::Prompt);
                return self.got_links(term, vec![link]).chain(self.pick_first(term));
            }
        }
        Task::none()
    }

    /// Goes on to the next link from the one that is picked, round and round.
    fn pick_next(&mut self, term: &Term, down: bool) -> Task<Message> {
        if let Some(state) = self.links.as_mut().filter(|s| s.ready && !s.links.is_empty()) {
            let all = state.links.len();
            let at = match (state.picked.take(), down) {
                (Some(at), true) => (at + 1) % all,
                (Some(at), false) => (at + all - 1) % all,
                (None, true) => 0,
                (None, false) => all - 1,
            };
            state.typed.clone_from(&state.labels[at]);
        }
        self.pick(term)
    }

    pub(super) fn pick_first(&mut self, term: &Term) -> Task<Message> {
        if let Some(state) = &mut self.links {
            state.typed = state.labels.first().cloned().unwrap_or_default();
        }
        self.pick(term)
    }
}
