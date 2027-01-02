//! The clipboard: pastes, programs that want it, and the questions about both.

use haiiro_iced::iced::Task;

use super::*;

/// Who a question is about.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Who {
    /// 0 when it isn't known.
    pub pid: i32,
    pub name: String,
    /// The machine, as the shell there says.
    pub host: Option<String>,
    /// It asks for itself, and nobody talks through it.
    pub known: bool,
}

#[derive(Debug)]
pub enum About {
    /// A paste that would run.
    Paste { selection: bool, runs: bool },
    /// The program wants to know what is on the clipboard. `None` while that is looked at.
    Read { primary: bool, offer: Option<Offer> },
    /// It wants to copy something.
    Write { primary: bool },
}

#[derive(Debug)]
pub struct Ask {
    pub id: u64,
    pub about: About,
    pub who: Who,
    pub preview: Preview,
}

/// A program that may read the clipboard while it runs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Grant {
    pub pid: i32,
    /// When it started, or another could come by its number.
    pub since: u64,
}

const LARGE: &str = "there is more on the clipboard than a program gets";

impl Hand {
    /// Who gets what is typed now.
    pub(super) fn who(&self, term: &Term) -> Who {
        let host = self.folder.as_ref().and_then(|f| f.host.clone());
        match term.front() {
            Some(front) => Who {
                pid: front.pid,
                known: host.is_none() && !front.first && itself(&front.name),
                name: unwrapped(&front.name).to_owned(),
                host,
            },
            None => Who {
                pid: 0,
                name: "this program".into(),
                host,
                known: false,
            },
        }
    }

    pub(super) fn ask(&mut self, term: &Term, about: About, who: Who, text: Clean) {
        let id = self.id();
        let mut ask = Ask {
            id,
            about,
            who,
            preview: Preview::new(text),
        };
        view::fit(&term.frame(), &mut ask);
        self.asks.push_back(ask);
        if self.asks.len() == 1 {
            self.next();
        }
    }

    /// The question at the front is a new one.
    pub(super) fn next(&mut self) {
        match self.asks.front().map(|a| &a.about) {
            Some(About::Read { .. } | About::Write { .. }) => self.arm.asked(),
            _ => self.arm.ask(),
        }
        self.menu = None;
        self.hover = None;
        self.drag = None;
    }

    /// The question is on the screen for the first time, or what it is about has only now been seen.
    pub(super) fn shown(&mut self, id: u64, part: Part) -> Task<Message> {
        if self.hidden {
            return Task::none();
        }
        if self.mode == Mode::Links && self.links.as_ref().is_some_and(|l| l.id == id) {
            if self.links.as_ref().and_then(Links_::part) == Some(part) {
                self.arm.drawn();
            }
            return self.tick(id);
        }
        if self.aimed.0 == id {
            self.aimed.1 = true;
        }
        let Some(ask) = self.asks.front_mut().filter(|a| a.id == id) else {
            return Task::none();
        };
        if let About::Read { primary, offer: None } = ask.about {
            let offered = self.offered.clone();
            return away(
                move || offered(primary),
                move |offer| Own::Offered(id, Offered(offer)),
            );
        }
        ask.preview.seen(part);
        self.arm.drawn();
        self.tick(id)
    }

    /// Draws the wait for this question until it is over.
    pub(super) fn tick(&mut self, id: u64) -> Task<Message> {
        if self.ticks == Some(id) || self.arm.waited() {
            return Task::none();
        }
        self.ticks = Some(id);
        after(TICK, Own::Tick(id))
    }

    /// A key went down that is no answer: somebody types, and doesn't look.
    pub(super) fn no_answer(&mut self, id: u64) -> Task<Message> {
        self.arm.again();
        self.tick(id)
    }

    pub(super) fn got_offer(&mut self, term: &Term, id: u64, offer: Offer) -> Task<Message> {
        let next = self.id();
        let Some(ask) = self.asks.front_mut().filter(|a| a.id == id) else {
            return Task::none();
        };
        let About::Read { offer: place, .. } = &mut ask.about else {
            return Task::none();
        };
        let clean = match &offer {
            Offer::Text(text) => Clean::new(text),
            _ => Clean::default(),
        };
        let why = match &offer {
            Offer::Text(_) if clean.too_much() => LARGE,
            Offer::Text(_) if clean.text.is_empty() => "there is no text on the clipboard",
            Offer::Text(_) => {
                ask.preview = Preview::new(clean);
                *place = Some(offer);
                view::fit(&term.frame(), ask);
                // Now there is something to read before the answer. An answer to what was there before isn't
                // one to this.
                ask.id = next;
                self.arm.asked();
                return Task::none();
            }
            Offer::Secret => "what is on the clipboard is a password, and stays here",
            Offer::Empty => "there is no text on the clipboard",
            Offer::Large => LARGE,
            Offer::Unknown => "can't tell what is on the clipboard, so it stays here",
        };
        let who = ask.who.name.clone();
        self.end_ask(term, None);
        self.say("CLIP", format!("{who} asked for the clipboard: {why}"), false)
    }

    /// The question at the front is answered. `text` is what a program that asked for the clipboard gets.
    pub(super) fn end_ask(&mut self, term: &Term, text: Option<String>) {
        let Some(ask) = self.asks.pop_front() else { return };
        if matches!(ask.about, About::Read { .. }) {
            term.answer_clipboard(text);
        }
        self.next();
    }

    pub(super) fn answer_key(&mut self, term: &Term, key: &KeyPress, fresh: bool) -> Task<Message> {
        let Some(ask) = self.asks.front_mut() else {
            return Task::none();
        };
        let id = ask.id;
        let plain = !(key.mods.control() || key.mods.alt() || key.mods.logo());
        let letter = key.text.as_deref().filter(|_| plain && fresh);
        let answer = match &key.key {
            Key::Named(Named::Escape) if fresh => Answered::Safe,
            Key::Named(Named::Enter) if fresh && plain => {
                if ask.preview.read && self.arm.waited() {
                    return self.answer(term, id, Answered::Yes);
                }
                // what isn't read yet is shown first
                if !ask.preview.read {
                    ask.preview.next();
                }
                return self.no_answer(id);
            }
            Key::Named(named) => {
                match named {
                    Named::ArrowDown => ask.preview.scroll(1),
                    Named::ArrowUp => ask.preview.scroll(-1),
                    Named::PageDown => ask.preview.page(true),
                    Named::PageUp => ask.preview.page(false),
                    Named::Home => ask.preview.end(false),
                    Named::End => ask.preview.end(true),
                    _ => {}
                }
                return self.no_answer(id);
            }
            _ => match (letter, &ask.about) {
                (Some("1"), About::Paste { .. }) | (Some("a"), About::Read { .. }) => Answered::Other(0),
                _ => return self.no_answer(id),
            },
        };
        if answer != Answered::Safe && !self.arm.waited() {
            return self.no_answer(id);
        }
        self.answer(term, id, answer)
    }

    /// An answer that was given for sure: the wait is over, and a yes has seen the end.
    pub(super) fn answer(&mut self, term: &Term, id: u64, answer: Answered) -> Task<Message> {
        let Some(ask) = self.asks.front().filter(|a| a.id == id) else {
            return Task::none();
        };
        if answer != Answered::Safe && !(ask.preview.read && self.arm.waited()) {
            return Task::none();
        }
        if answer != Answered::Safe && self.who(term).pid != ask.who.pid {
            // what was asked for one program isn't answered for another
            self.end_ask(term, None);
            return self.say(
                "SEANCE",
                "another program is in front now, so nothing was done",
                false,
            );
        }
        match (&ask.about, answer) {
            (about, Answered::Safe) => {
                if !matches!(about, About::Paste { .. }) {
                    self.refused = Some((ask.who.pid, Instant::now() + NO, false));
                }
                self.end_ask(term, None);
            }
            (About::Paste { .. }, Answered::Yes) => {
                let text = ask.preview.text().text.clone();
                self.end_ask(term, None);
                self.send(term, text, true);
            }
            (About::Paste { .. }, Answered::Other(0)) => {
                let text = ask.preview.text().first().to_owned();
                self.end_ask(term, None);
                self.send(term, text, true);
            }
            (About::Read { offer, .. }, answer) => {
                // what was shown, without what was left out
                let text = match offer {
                    Some(Offer::Text(_)) => ask.preview.text().text.clone(),
                    _ => return Task::none(),
                };
                if answer != Answered::Yes {
                    let grant = ask.who.known.then_some(ask.who.pid).and_then(|pid| {
                        Some(Grant {
                            pid,
                            since: started(pid)?,
                        })
                    });
                    if answer != Answered::Other(0) || grant.is_none() {
                        return Task::none();
                    }
                    self.grant = grant;
                }
                self.end_ask(term, Some(text));
            }
            (About::Write { primary }, Answered::Yes) => {
                let (primary, text) = (*primary, ask.preview.text().text.clone());
                let who = ask.who.clone();
                self.end_ask(term, None);
                return self.copied(&who, text, primary);
            }
            _ => {}
        }
        Task::none()
    }

    /// A yes by gamepad has to be held, as A goes down now. Otherwise A is just enter: it shows more of a
    /// question, or opens a link that goes where it says.
    pub fn holds(&self) -> bool {
        match self.asks.front() {
            Some(ask) => ask.preview.read,
            None => self.mode == Mode::Links && self.picked().is_some_and(|l| l.tricks && l.target.opens()),
        }
    }

    /// What a yes would be for now, a question or a link that needs one. What is held for one isn't for another.
    pub fn holds_for(&self) -> Option<(u64, (usize, usize))> {
        match self.asks.front() {
            Some(ask) => Some((ask.id, (0, 0))),
            None => self
                .links
                .as_ref()
                .filter(|_| self.holds())
                .and_then(|l| Some((l.id, l.part()?))),
        }
    }

    /// An answer by gamepad. [`Hand::asks`] says when A, B, X and Y are for here; A counts once it was held.
    /// A link that needs that ([`Hand::holds`]) takes them, too.
    pub fn pad(&mut self, term: &Term, button: Answered) -> Task<Message> {
        if let Some(id) = self.links.as_ref().filter(|_| !self.asks()).map(|l| l.id) {
            match button {
                Answered::Yes => return self.follow(term, id, true),
                Answered::Safe => self.end_links(term),
                Answered::Other(_) => return self.follow(term, id, false),
            }
            return Task::none();
        }
        let Some(ask) = self.asks.front_mut() else {
            return Task::none();
        };
        if button == Answered::Yes && !ask.preview.read {
            ask.preview.next();
            return Task::none();
        }
        let id = ask.id;
        self.answer(term, id, button)
    }

    pub(super) fn send(&mut self, term: &Term, text: String, anyway: bool) -> u64 {
        let id = self.id();
        // counted before it is on its way, as a key is: a paste that is asked about first counts once more
        if let Some(suggest) = &mut self.suggest {
            suggest.other(term, || {});
        }
        self.tell(term, move |r, core| r.paste(core, id, &text, anyway));
        id
    }

    pub(super) fn paste(&mut self, term: &Term, text: Option<String>, selection: bool) -> Task<Message> {
        let text = text.map(|t| Clean::new(&t)).unwrap_or_default();
        if self.asks() {
            return Task::none();
        }
        if text.text.is_empty() {
            let what = if selection {
                "nothing is selected"
            } else {
                "there is no text on the clipboard"
            };
            return self.say("PASTE", what, false);
        }
        let several = text.ended() > 0;
        if several && self.settings.lines == Lines::Ask {
            if text.too_much() {
                return self.too_much(&text);
            }
            let who = self.who(term);
            self.ask(
                term,
                About::Paste {
                    selection,
                    runs: false,
                },
                who,
                text,
            );
            return Task::none();
        }
        let anyway = self.settings.lines == Lines::Paste;
        let id = self.send(term, text.text.clone(), anyway);
        self.pastes.insert(id, (text, selection));
        Task::none()
    }

    /// Nobody can read that much, so nobody is asked either.
    fn too_much(&mut self, text: &Clean) -> Task<Message> {
        let what = count(text.lines(), "line");
        self.say(
            "PASTE",
            format!("{what} would run as they land, more than can be shown, so nothing was pasted"),
            true,
        )
    }

    pub(super) fn pasted(&mut self, term: &Term, id: u64, became: widget::Paste) -> Task<Message> {
        let Some((text, selection)) = self.pastes.remove(&id) else {
            return Task::none();
        };
        match became {
            widget::Paste::WouldRun if text.too_much() => self.too_much(&text),
            widget::Paste::WouldRun => {
                let who = self.who(term);
                self.ask(
                    term,
                    About::Paste {
                        selection,
                        runs: true,
                    },
                    who,
                    text,
                );
                Task::none()
            }
            widget::Paste::Sent if text.left_out > 0 => {
                let what = count(text.left_out, "control character");
                self.say("PASTE", format!("{what} left out of the paste"), false)
            }
            _ => Task::none(),
        }
    }

    /// A program copied something.
    pub(super) fn copied(&mut self, who: &Who, text: String, primary: bool) -> Task<Message> {
        let what = match text.lines().count() {
            0 | 1 => count(text.chars().count(), "character"),
            lines => count(lines, "line"),
        };
        let write = if primary {
            clipboard::write_primary(text)
        } else {
            clipboard::write(text)
        };
        Task::batch([
            write,
            self.say("COPY", format!("{} copied {what}", view::named(who)), false),
        ])
    }

    /// It may read while it runs, and it is still the one that runs.
    pub(super) fn granted(&self, who: &Who) -> bool {
        self.grant
            .is_some_and(|g| g.pid == who.pid && who.known && started(g.pid) == Some(g.since))
    }

    /// It got a no a moment ago, which counts for this too.
    pub(super) fn no_again(&mut self, who: &Who) -> bool {
        let now = Instant::now();
        match &mut self.refused {
            Some((pid, until, _)) if *pid == who.pid && now < *until => {
                *until = now + NO;
                true
            }
            _ => false,
        }
    }

    pub(super) fn asked_clipboard(
        &mut self,
        term: &Term,
        clipboard: &Clipboard,
        in_front: bool,
    ) -> Task<Message> {
        match clipboard {
            Clipboard::Write { text, primary } => {
                if !in_front || text.is_empty() || self.settings.write == Write::Never {
                    return Task::none();
                }
                let who = self.who(term);
                if self.settings.write == Write::Yes {
                    return self.copied(&who, text.clone(), *primary);
                }
                if self.no_again(&who) {
                    return Task::none();
                }
                // One at a time: a second can't take the place of the one that is being read.
                if self.asks.iter().any(|a| matches!(a.about, About::Write { .. })) {
                    return Task::none();
                }
                let clean = Clean::new(text);
                if clean.too_much() {
                    let who = view::named(&who);
                    return self.say(
                        "CLIP",
                        format!("{who} wanted to copy more than can be shown, and nothing was copied"),
                        false,
                    );
                }
                self.ask(term, About::Write { primary: *primary }, who, clean);
                Task::none()
            }
            Clipboard::Read { primary } => {
                if self.settings.read == Read::Never {
                    term.answer_clipboard(None);
                    return Task::none();
                }
                let who = self.who(term);
                let said = self.refused.is_some_and(|(.., said)| said);
                if self.no_again(&who) {
                    term.answer_clipboard(None);
                    if said {
                        return Task::none();
                    }
                    self.refused = self.refused.map(|(pid, until, _)| (pid, until, true));
                    return self.say(
                        "CLIP",
                        format!("{} asked again and got nothing", view::named(&who)),
                        false,
                    );
                }
                let about = About::Read {
                    primary: *primary,
                    offer: None,
                };
                if self.granted(&who) && in_front && !self.asks() {
                    let (offered, primary) = (self.offered.clone(), *primary);
                    return away(move || offered(primary), |offer| Own::Offered(0, Offered(offer)));
                }
                self.ask(term, about, who, Clean::default());
                Task::none()
            }
        }
    }
}

/// The name of a program without what Nix puts around it: `.nvim-wrapped`. The kernel keeps 15 letters
/// of a name, so the end can be missing.
pub fn unwrapped(name: &str) -> &str {
    let Some(inner) = name.strip_prefix('.') else {
        return name;
    };
    const END: &str = "-wrapped";
    let cut = if name.len() >= 15 { 1 } else { END.len() };
    let end = (cut..=END.len())
        .rev()
        .find_map(|n| inner.strip_suffix(&END[..n]));
    end.filter(|inner| !inner.is_empty()).unwrap_or(name)
}

/// Editors: when they ask for the clipboard, it is for a paste in them. Whatever else asks may only show
/// what somebody else wrote, or run others inside.
fn itself(name: &str) -> bool {
    const EDITORS: [&str; 14] = [
        "nvim", "vim", "vi", "view", "vimdiff", "hx", "helix", "kak", "micro", "emacs", "nano", "vis", "amp",
        "zee",
    ];
    EDITORS.contains(&unwrapped(name))
}

/// Programs that others talk through, so the folder and the files here aren't theirs.
pub fn through(name: &str) -> bool {
    const THROUGH: [&str; 34] = [
        "ssh",
        "autossh",
        "sshpass",
        "sftp",
        "mosh-client",
        "mosh",
        "et",
        "telnet",
        "tmux: client",
        "tmux",
        "screen",
        "zellij",
        "abduco",
        "dtach",
        "docker",
        "podman",
        "distrobox",
        "toolbox",
        "kubectl",
        "incus",
        "lxc",
        "machinectl",
        "nsenter",
        "bwrap",
        "script",
        "picocom",
        "minicom",
        "waypipe",
        "su",
        "sudo",
        "sudo-rs",
        "doas",
        "run0",
        "pkexec",
    ];
    THROUGH.contains(&unwrapped(name))
}

/// When a program started, in the kernel's own count.
pub fn started(pid: i32) -> Option<u64> {
    let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
    // its name is in brackets and can have any of them in it
    let (_, rest) = stat.rsplit_once(')')?;
    rest.split_whitespace().nth(19)?.parse().ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nix_puts_a_name_around_the_name() {
        for (name, is) in [
            (".nvim-wrapped", "nvim"),
            (".podman-wrapped", "podman"),
            (".distrobox-wrap", "distrobox"),
            (".toolbox-wrapp", ".toolbox-wrapp"),
            (".machinectl-wra", "machinectl"),
            (".-wrapped", ".-wrapped"),
            (".hidden", ".hidden"),
            ("nvim-wrapped", "nvim-wrapped"),
        ] {
            assert_eq!(unwrapped(name), is);
        }
        for name in [".podman-wrapped", "su", "kubectl", "bash", "nix", "less", "cat"] {
            assert!(!itself(name), "{name}");
        }
        assert!(itself("nvim") && itself(".hx-wrapped") && through(".podman-wrapped"));
    }
}
