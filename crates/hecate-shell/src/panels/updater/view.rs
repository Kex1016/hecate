//! Drawing (the app boards' UpdaterList, UpdaterApps, UpdaterFirmware and UpdaterStates).

use haiiro_iced::tokens::Role;
use haiiro_iced::{
    Frame, Ink, InkButton, ListRow, PromptLine, TextInput, badge, body, caption, chip, deco, hint, hr, rich,
    text,
};
use haiiro_iced::{draw, scroll, slider::Job};
use iced::widget::{Column, Row, Space, container};
use iced::{Alignment, Element, Length, Padding};

use super::jobs::{ASKS_NEW, ItemState, Question};
use super::{Asking, Message, Mode, Outcome, PASSWORD_FIELD, Page, QUESTION, Source, Updater, logic};
use crate::panels::common;
use crate::panels::quick::support;
use crate::services::updates::fwupd;

const WIDTH: f32 = 620.;
const WIDE: f32 = 920.;
/// How much of a list shows before it scrolls.
const TALL: f32 = 560.;
/// The name column of the first page.
const NAMES: f32 = 96.;

fn plural(n: i64, one: &str) -> String {
    format!("{n} {one}{}", if n == 1 { "" } else { "s" })
}

fn short(s: &Option<String>) -> String {
    s.as_deref().unwrap_or("").chars().take(7).collect()
}

fn para<'a>(words: impl Into<String>, ink: Ink) -> Element<'a, Message> {
    body(words.into()).ink(ink).wrap().width(Length::Fill).into()
}

fn note<'a>(words: impl Into<String>, ink: Ink) -> Element<'a, Message> {
    caption(words.into()).ink(ink).wrap().width(Length::Fill).into()
}

fn buttons<'a>(list: impl IntoIterator<Item = Element<'a, Message>>) -> Element<'a, Message> {
    Row::with_children(list)
        .spacing(8)
        .align_y(Alignment::Center)
        .into()
}

/// A line under a source's row.
fn under<'a>(e: impl Into<Element<'a, Message>>) -> Element<'a, Message> {
    container(e)
        .padding(Padding {
            left: NAMES + 24.,
            ..Padding::ZERO
        })
        .width(Length::Fill)
        .into()
}

/// An app's first letter on a colour of its own; a runtime has a dot.
fn lettered<'a>(name: &str, runtime: bool) -> Element<'a, Message> {
    const INKS: [Ink; 4] = [Ink::Iris, Ink::Foam, Ink::Pine, Ink::Rose];
    let first = name.chars().next().filter(|_| !runtime);
    let ink = first.map_or(Ink::InkMuted, |c| {
        INKS[c.to_ascii_lowercase() as usize % INKS.len()]
    });
    badge(
        first.map_or_else(|| "·".to_owned(), |c| c.to_uppercase().to_string()),
        ink,
    )
}

/// What changes, `from → to`, a note and a size, in one line.
fn change<'a>(
    mark: Option<Element<'a, Message>>,
    name: &str,
    from: &str,
    to: &str,
    note: (String, Ink),
    size: u64,
) -> Element<'a, Message> {
    let mut row = Row::new().spacing(12).align_y(Alignment::Center);
    let wide = if mark.is_some() { 190. } else { 220. };
    if let Some(mark) = mark {
        row = row.push(container(mark).width(18.));
    }
    row.push(text(Role::Body, name.to_owned()).truncate().width(wide))
        .push(
            text(Role::Body, format!("{from} → {to}"))
                .ink(Ink::Subtle)
                .truncate()
                .width(Length::Fill),
        )
        .push(caption(note.0).ink(note.1))
        .push(caption(logic::size(size)).ink(Ink::InkMuted).right().width(72.))
        .into()
}

/// What `fwupdmgr` said at the end of an install that went well: it may ask for something.
fn last_words<'a>(f: Frame<'a, Message>, lines: &[String]) -> Frame<'a, Message> {
    match lines.iter().rev().find(|l| !l.trim().is_empty()) {
        Some(line) => f.push(para(logic::said(line), Ink::Subtle)),
        None => f,
    }
}

fn device_note(d: &fwupd::Device) -> (String, Ink) {
    if d.staged.is_some() {
        ("installs on the next restart".into(), Ink::Foam)
    } else if !d.supported {
        ("its maker publishes none here".into(), Ink::InkMuted)
    } else if d.upgrade.is_none() {
        ("up to date".into(), Ink::InkMuted)
    } else if d.reboot || d.capsule {
        ("restarts to install".into(), Ink::Gold)
    } else {
        ("newer firmware".into(), Ink::Gold)
    }
}

impl Updater {
    fn header(&self) -> (String, Ink) {
        if matches!(&self.asking, Some(a) if matches!(a.question, Question::Firmware(_))) {
            return ("fwupd: asks".into(), Ink::Gold);
        }
        match self.page() {
            Page::Password => (
                format!("sudo: update-cakeos apply --mode {}", self.mode.word()),
                Ink::Gold,
            ),
            Page::Progress => match self.outcome {
                Outcome::Ok => ("update-cakeos: done".into(), Ink::Foam),
                Outcome::Failed => ("update-cakeos: failed".into(), Ink::Love),
                _ => (
                    format!("update-cakeos: apply --mode {}", self.apply_mode.word()),
                    Ink::Pine,
                ),
            },
            Page::Overview => ("updates: check".into(), Ink::Pine),
            Page::Apps => (
                "updates: apps".into(),
                if self.asking.is_some() {
                    Ink::Gold
                } else {
                    Ink::Pine
                },
            ),
            Page::Firmware if self.on_battery_at.is_some() => ("updates: firmware waits".into(), Ink::Love),
            Page::Firmware => ("updates: firmware".into(), Ink::Pine),
            Page::Updating => {
                let n = self.apps.items.len();
                let failed = self.apps.failed().count();
                if !self.apps.finished {
                    (format!("flatpak: update {}", plural(n as i64, "app")), Ink::Pine)
                } else if failed > 0 {
                    (format!("flatpak: {failed} of {n} failed"), Ink::Love)
                } else {
                    ("flatpak: done".into(), Ink::Foam)
                }
            }
            Page::Flashing => match &self.firmware {
                Some(f) if f.running() => ("fwupd: installing".into(), Ink::Gold),
                Some(f) if f.result.as_ref().is_some_and(Result::is_err) => {
                    ("fwupd: failed".into(), Ink::Love)
                }
                Some(f) if f.waits_for_restart() => ("fwupd: staged".into(), Ink::Foam),
                _ => ("fwupd: done".into(), Ink::Foam),
            },
        }
    }

    pub(super) fn window<'a>(&'a self) -> Element<'a, Message> {
        if let Some(q) = &self.asking {
            return self.question_window(q);
        }
        let (label, tone) = self.header();
        let width = match self.page() {
            Page::Overview | Page::Apps | Page::Firmware if self.on_battery_at.is_none() => WIDE,
            _ => WIDTH,
        };
        let mut f = Frame::new().label(label).tone(tone).width(width).gap(10.);
        f = match self.page() {
            Page::Overview => self.overview(f),
            Page::Apps => self.apps_page(f),
            Page::Firmware => self.firmware_page(f),
            Page::Password => self.password_page(f),
            Page::Progress => self.progress_page(f),
            Page::Updating => self.updating_page(f),
            Page::Flashing => self.flashing_page(f),
        };
        for (key, does) in self.hints() {
            f = f.foot(hint(key, does));
        }
        f.into()
    }

    fn hints(&self) -> Vec<(&'static str, &'static str)> {
        match self.page() {
            Page::Overview => vec![
                ("j k", "move"),
                ("enter", "what changed"),
                ("u", "update this one"),
                ("r", "check again"),
                ("esc", "close"),
            ],
            Page::Apps => vec![
                ("j k", "move"),
                ("u", "update this one"),
                ("x", "remove unused"),
                ("esc", "back"),
            ],
            Page::Firmware => vec![("j k", "move"), ("u", "update this one"), ("esc", "back")],
            Page::Password => vec![("enter", "run"), ("esc", "back")],
            Page::Progress => vec![("esc", if self.applying { "hide" } else { "close" })],
            Page::Updating => vec![("esc", if self.apps.finished { "close" } else { "hide" })],
            Page::Flashing => vec![(
                "esc",
                if self.firmware.as_ref().is_some_and(|f| f.running()) {
                    "hide"
                } else {
                    "close"
                },
            )],
        }
    }

    // ---- the list of sources ------------------------------------------------------------

    fn source_row<'a>(
        &'a self,
        at: usize,
        name: &'static str,
        says: String,
        ink: Ink,
        actions: Vec<Element<'a, Message>>,
    ) -> Element<'a, Message> {
        let mut row = ListRow::new(says)
            .label_ink(ink)
            .leading(text(Role::Body, name).ink(Ink::Foam).width(NAMES))
            .selected(self.at == at)
            .on_press(Message::Select(at));
        for a in actions {
            row = row.push(a);
        }
        row.into()
    }

    fn overview<'a>(&'a self, mut f: Frame<'a, Message>) -> Frame<'a, Message> {
        let i = &self.info;
        let now = support::now_ms() / 1000;
        let checked = if i.checking {
            "checking…".to_owned()
        } else if i.failed() {
            let next = i
                .retry_at
                .map_or_else(String::new, |t| format!(" · next try in {}", until(t, now)));
            format!("tried {}{next}", logic::when(i.checked, now))
        } else if i.checked > 0 {
            format!("checked {}", logic::when(i.checked, now))
        } else {
            String::new()
        };
        f = f.push(
            Row::new()
                .push(rich(
                    PromptLine::new()
                        .at()
                        .path("~")
                        .arrow()
                        .cmd("updates")
                        .arg("check")
                        .segments(),
                ))
                .push(Space::new().width(Length::Fill))
                .push(caption(checked).ink(Ink::InkMuted)),
        );
        let mut rows = Column::new().spacing(6).width(Length::Fill);
        for (at, source) in self.sources().into_iter().enumerate() {
            if at > 0 {
                rows = rows.push(hr());
            }
            rows = match source {
                Source::System => self.system_rows(rows, at, now),
                Source::Packages => {
                    let (says, ink) = match (&i.packages.error, i.packages.found) {
                        (Some(e), _) => (format!("couldn't check · {e}"), Ink::Love),
                        (None, Some(0)) => ("up to date".into(), Ink::Text),
                        (None, n) => (
                            format!("{} wait · pacman and the AUR", plural(n.unwrap_or(0), "package")),
                            Ink::Text,
                        ),
                    };
                    rows.push(self.source_row(at, "packages", says, ink, Vec::new()))
                }
                Source::Apps => self.apps_rows(rows, at, now),
                Source::Firmware => self.firmware_rows(rows, at, now),
            };
        }
        if self.sources().is_empty() {
            rows = rows.push(para(
                if i.checking {
                    "Checking for updates…"
                } else {
                    "Nothing on this machine can be checked."
                },
                Ink::Subtle,
            ));
        }
        f = f.push(container(scroll(rows)).max_height(TALL));
        f = f.push(hr());
        if i.flatpak.present() {
            f = f.push(note(
                "Each source updates on its own. New apps are found on the web.",
                Ink::InkMuted,
            ));
        }
        let mut row = vec![
            InkButton::new("check again")
                .flat()
                .disabled(i.checking)
                .on_press(Message::CheckAgain)
                .into(),
        ];
        if i.flatpak.present() {
            row.push(
                InkButton::new("flathub.org")
                    .flat()
                    .on_press(Message::Browse("xdg-open https://flathub.org"))
                    .into(),
            );
            if has_discover() {
                row.push(
                    InkButton::new("discover")
                        .flat()
                        .on_press(Message::Browse("plasma-discover"))
                        .into(),
                );
            }
        }
        row.push(InkButton::new("later").muted().on_press(Message::Close).into());
        f.push(buttons(row))
    }

    fn system_rows<'a>(&'a self, mut rows: Column<'a, Message>, at: usize, now: i64) -> Column<'a, Message> {
        let i = &self.info;
        let status = i.system.found.as_ref();
        let nothing = status.is_some_and(|s| s.behind == Some(0));
        let says = |s: &logic::Status| match s.behind {
            Some(0) => format!("up to date · {} is {}", short(&s.installed), s.branch),
            None => format!(
                "Installed version unknown. {} is at {}.",
                s.branch,
                short(&s.latest)
            ),
            Some(n) => format!(
                "You're on {}. {} is {} ahead.",
                short(&s.installed),
                s.branch,
                plural(n, "commit")
            ),
        };
        let (line, ink) = match (&i.system.error, status) {
            (Some(e), _) => (format!("couldn't check · {e}"), Ink::Love),
            (None, Some(s)) => (says(s), Ink::Text),
            (None, None) => ("checking…".into(), Ink::Subtle),
        };
        let busy = self.busy() || !i.cakeos();
        let (boot, switch) = if nothing {
            ("rebuild on next boot", "rebuild now")
        } else {
            ("apply on next boot", "apply now")
        };
        let mut actions: Vec<Element<'a, Message>> = Vec::new();
        if i.cakeos() {
            let apply = InkButton::new(boot)
                .disabled(busy)
                .on_press(Message::Choose(Mode::Boot));
            let now_ = InkButton::new(switch)
                .disabled(busy)
                .on_press(Message::Choose(Mode::Switch));
            actions.push(if nothing { apply.flat() } else { apply.gold() }.into());
            actions.push(if nothing { now_.flat() } else { now_.pine() }.into());
        }
        rows = rows.push(self.source_row(at, "cakeos", line, ink, actions));
        let Some(s) = status else { return rows };
        if i.system.error.is_some() {
            return rows.push(under(note(
                format!("last answer, {}: {}", logic::when(i.system.at, now), says(s)),
                Ink::InkMuted,
            )));
        }
        let shown = if self.all_commits { s.commits.len() } else { 3 };
        for c in s.commits.iter().take(shown) {
            rows = rows.push(under(
                Row::new()
                    .spacing(8)
                    .push(text(Role::Body, c.sha.chars().take(7).collect::<String>()).ink(Ink::Gold))
                    .push(text(Role::Body, c.subject.clone()).truncate().width(Length::Fill))
                    .push(caption(logic::ago(&c.date, now)).ink(Ink::InkMuted)),
            ));
        }
        if s.commits.len() > shown {
            rows = rows.push(under(note(
                format!("{} more · enter lists them", s.commits.len() - shown),
                Ink::InkMuted,
            )));
        }
        rows
    }

    fn apps_rows<'a>(&'a self, mut rows: Column<'a, Message>, at: usize, now: i64) -> Column<'a, Message> {
        let i = &self.info;
        let report = i.flatpak.found.as_ref();
        let waiting = self.waiting_apps();
        let (says, ink) = match (&i.flatpak.error, report) {
            (Some(e), _) => (format!("couldn't check · {e}"), Ink::Love),
            (None, Some(r)) if r.apps.is_empty() => {
                // not "up to date" when somebody couldn't be asked
                let said = if r.silent.is_empty() {
                    "up to date"
                } else {
                    "no updates found"
                };
                (format!("{said} · {} installed", r.installed), Ink::Text)
            }
            (None, Some(r)) => {
                let apps = r.apps.iter().filter(|a| !a.runtime).count() as i64;
                let runtimes = r.apps.len() as i64 - apps;
                let what = match (apps, runtimes) {
                    (a, 0) => plural(a, "app"),
                    (0, r) => plural(r, "runtime"),
                    (a, r) => format!("{} and {}", plural(a, "app"), plural(r, "runtime")),
                };
                let from = r
                    .apps
                    .first()
                    .filter(|one| r.apps.iter().all(|a| a.origin == one.origin))
                    .map_or_else(String::new, |one| format!(", from {}", one.origin));
                (
                    format!("{what}{from} · {} to fetch", logic::size(r.to_fetch())),
                    Ink::Text,
                )
            }
            (None, None) => ("checking…".into(), Ink::Subtle),
        };
        let mut actions: Vec<Element<'a, Message>> = Vec::new();
        if !waiting.is_empty() {
            actions.push(
                InkButton::new(format!("update all {}", waiting.len()))
                    .pine()
                    .disabled(self.busy())
                    .on_press(Message::UpdateAll)
                    .into(),
            );
        }
        if report.is_some() {
            actions.push(
                InkButton::new("open")
                    .flat()
                    .on_press(Message::Go(Page::Apps))
                    .into(),
            );
        }
        rows = rows.push(self.source_row(at, "apps", says, ink, actions));
        if let Some(silent) = report.and_then(|r| logic::silent_note(&r.silent)) {
            rows = rows.push(under(note(silent, Ink::Gold)));
        }
        if i.flatpak.error.is_some() {
            if report.is_some() {
                rows = rows.push(under(note(
                    format!(
                        "last answer, {}: {} waiting",
                        logic::when(i.flatpak.at, now),
                        waiting.len()
                    ),
                    Ink::InkMuted,
                )));
            }
            return rows;
        }
        for a in waiting.iter().take(5) {
            let said = if let Some((why, _)) = logic::held(a) {
                (why.into(), Ink::Gold)
            } else if a.running {
                ("open: changes at next start".into(), Ink::Subtle)
            } else if a.runtime {
                ("a runtime".into(), Ink::InkMuted)
            } else {
                (String::new(), Ink::InkMuted)
            };
            let mark = lettered(&a.name, a.runtime);
            rows = rows.push(under(change(Some(mark), &a.name, &a.from, &a.to, said, a.size)));
        }
        if waiting.len() > 5 {
            rows = rows.push(under(note(format!("{} more", waiting.len() - 5), Ink::InkMuted)));
        }
        rows
    }

    fn firmware_rows<'a>(
        &'a self,
        mut rows: Column<'a, Message>,
        at: usize,
        now: i64,
    ) -> Column<'a, Message> {
        let i = &self.info;
        let report = i.firmware.found.as_ref();
        let waiting = report.map_or(0, |r| r.waiting().count());
        let staged = report.map_or(0, |r| r.staged().count());
        let old = report
            .and_then(|r| r.fetched)
            .filter(|&t| now - t > fwupd::OLD_LIST);
        let (says, ink) = match (&i.firmware.error, report) {
            (Some(e), _) => (format!("couldn't check · {e}"), Ink::Love),
            (None, Some(r)) if waiting > 0 => (
                format!(
                    "{} newer firmware",
                    if r.waiting().count() == 1 {
                        "1 device has".to_owned()
                    } else {
                        format!("{waiting} devices have")
                    }
                ),
                Ink::Text,
            ),
            (None, Some(_)) if staged > 0 => ("staged · installs on the next restart".into(), Ink::Foam),
            (None, Some(r)) => {
                let base = match old {
                    Some(t) => format!("up to date · from the list fetched on {}", logic::day(t)),
                    None => format!("up to date · {}", plural(r.devices.len() as i64, "device")),
                };
                (base, Ink::Text)
            }
            (None, None) => ("checking…".into(), Ink::Subtle),
        };
        let mut actions: Vec<Element<'a, Message>> = Vec::new();
        if waiting > 0 {
            actions.push(
                InkButton::new("update…")
                    .gold()
                    .disabled(self.busy())
                    .on_press(Message::Go(Page::Firmware))
                    .into(),
            );
        }
        if staged > 0 {
            actions.push(
                InkButton::new("restart now")
                    .gold()
                    .on_press(Message::Reboot)
                    .into(),
            );
        }
        if report.is_some() && waiting == 0 {
            actions.push(
                InkButton::new("open")
                    .flat()
                    .on_press(Message::Go(Page::Firmware))
                    .into(),
            );
        }
        rows = rows.push(self.source_row(at, "firmware", says, ink, actions));
        let Some(r) = report else { return rows };
        if i.firmware.error.is_some() {
            return rows.push(under(note(
                format!(
                    "last answer, {}: {waiting} waiting",
                    logic::when(i.firmware.at, now)
                ),
                Ink::InkMuted,
            )));
        }
        for d in r
            .devices
            .iter()
            .filter(|d| d.staged.is_some() || d.upgrade.is_some())
        {
            let to = d
                .staged
                .clone()
                .or_else(|| d.upgrade.as_ref().map(|u| u.version.clone()))
                .unwrap_or_default();
            let size = d.upgrade.as_ref().map_or(0, |u| u.size);
            rows = rows.push(under(change(
                None,
                &d.name,
                &d.version,
                &to,
                device_note(d),
                size,
            )));
        }
        rows
    }

    // ---- apps ---------------------------------------------------------------------------

    fn apps_page<'a>(&'a self, mut f: Frame<'a, Message>) -> Frame<'a, Message> {
        let waiting = self.waiting_apps();
        let report = self.info.flatpak.found.as_ref();
        let silent = report.and_then(|r| logic::silent_note(&r.silent));
        if waiting.is_empty() {
            let said = if silent.is_none() {
                "Every app is up to date."
            } else {
                "No updates found."
            };
            f = f.push(para(said, Ink::Text));
        } else {
            let mut rows = Column::new().spacing(2).width(Length::Fill);
            for (at, a) in waiting.iter().enumerate() {
                let mut row = ListRow::new(a.name.clone())
                    .meta(format!("{} → {} · {}", a.from, a.to, logic::size(a.size)))
                    .selected(at == self.at)
                    .on_press(Message::Select(at));
                if let Some((_, why)) = logic::held(a) {
                    row = row.push(caption(why).ink(Ink::Gold));
                }
                rows = rows.push(row);
            }
            f = f.push(container(scroll(rows)).max_height(220));
        }
        if let Some(silent) = silent {
            f = f.push(para(silent, Ink::Gold));
        }
        if let Some(a) = waiting.get(self.at) {
            let notes = self.notes.get(&a.reference).and_then(Option::as_ref);
            let mut head = format!("{} {}", a.name, a.to);
            if let Some(t) = notes.and_then(|n| n.released) {
                head.push_str(&format!(" — released {}", logic::day(t)));
            }
            head.push_str(&format!(" · {}", a.origin));
            if notes.is_some_and(|n| n.verified) {
                head.push_str(" · verified");
            }
            let mut detail = Column::new()
                .spacing(2)
                .width(Length::Fill)
                .push(para(head, Ink::Foam));
            match notes {
                Some(n) if !n.lines.is_empty() => {
                    for line in &n.lines {
                        detail = detail.push(para(format!("· {line}"), Ink::Subtle));
                    }
                }
                _ => detail = detail.push(note("No release notes.", Ink::InkMuted)),
            }
            f = f.push(hr());
            f = f.push(container(scroll(detail)).max_height(180));
        }
        if !self.unused.is_empty() {
            let size: u64 = self.unused.iter().map(|u| u.size).sum();
            let n = self.unused.len();
            f = f.push(hr());
            f = f.push(
                Row::new()
                    .spacing(12)
                    .align_y(Alignment::Center)
                    .push(
                        text(
                            Role::Body,
                            format!("{} {}", plural(n as i64, "unused runtime"), logic::size(size)),
                        )
                        .width(Length::Fill),
                    )
                    .push(
                        InkButton::new(if self.removing {
                            "removing…".to_owned()
                        } else {
                            format!("remove the unused {n}")
                        })
                        .love()
                        .disabled(self.busy())
                        .on_press(Message::RemoveUnused),
                    )
                    .push(caption("kept until you say so").ink(Ink::InkMuted)),
            );
        }
        let mut row: Vec<Element<'a, Message>> = Vec::new();
        if let Some(a) = waiting.get(self.at) {
            row.push(
                InkButton::new(format!("update {}", a.name))
                    .pine()
                    .disabled(self.busy())
                    .on_press(Message::UpdateOne(self.at))
                    .into(),
            );
            row.push(
                InkButton::new(format!("update all {}", waiting.len()))
                    .disabled(self.busy())
                    .on_press(Message::UpdateAll)
                    .into(),
            );
        }
        row.push(InkButton::new("back").muted().on_press(Message::Back).into());
        f.push(buttons(row))
    }

    fn updating_page<'a>(&'a self, mut f: Frame<'a, Message>) -> Frame<'a, Message> {
        let job = &self.apps;
        let mut rows = Column::new().spacing(8).width(Length::Fill);
        for item in &job.items {
            let (count, state) = match &item.state {
                ItemState::Waiting => ("waiting".to_owned(), Job::Waiting),
                ItemState::Checking => ("asking".to_owned(), Job::Preparing(0.)),
                ItemState::Running(at) => (format!("{:.0}%", at * 100.), Job::Running(*at)),
                ItemState::Done => ("done".to_owned(), Job::Done),
                ItemState::Skipped(why) => ((*why).to_owned(), Job::Waiting),
                ItemState::Failed(why) => (String::new(), Job::Failed(1., why.clone())),
            };
            rows = rows.push(haiiro_iced::progress(item.app.name.clone(), count, state));
        }
        f = f.push(container(scroll(rows)).max_height(320));
        if job.finished {
            for line in job.summary() {
                f = f.push(para(line, Ink::Text));
            }
            if job.disk_full {
                let free = logic::free_space("/var").map_or_else(String::new, |b| {
                    format!("/var has {} free. ", logic::size(b.max(1)))
                });
                f = f.push(para(
                    format!("{free}The old version is still installed and still works."),
                    Ink::Subtle,
                ));
            }
            if job.items.iter().any(|i| i.state == ItemState::Skipped(ASKS_NEW)) {
                f = f.push(para("Check the apps again to see what it asks for.", Ink::Subtle));
            }
        } else {
            let (done, all) = job.fetched();
            let mut line = format!(
                "{} of {}",
                if done == 0 {
                    "0 MiB".to_owned()
                } else {
                    logic::size(done)
                },
                logic::size(all)
            );
            if let Some(s) = &job.speed {
                line.push_str(&format!(" · {s}"));
            }
            f = f.push(note(line, Ink::InkMuted));
            f = f.push(note(
                "Hiding this window does not stop it. An app that is open keeps running the old version \
                 until it is closed.",
                Ink::InkMuted,
            ));
        }
        if self.show_log {
            f = f.push(log_box(&job.lines));
        }
        let mut row: Vec<Element<'a, Message>> = Vec::new();
        if !job.finished {
            row.push(InkButton::new("hide").on_press(Message::Close).into());
            row.push(
                InkButton::new("stop after this one")
                    .flat()
                    .disabled(job.stop_after)
                    .on_press(Message::StopAfter)
                    .into(),
            );
        } else {
            if job.failed().next().is_some() {
                row.push(
                    InkButton::new("try again")
                        .gold()
                        .disabled(self.busy())
                        .on_press(Message::TryAgain)
                        .into(),
                );
            }
            row.push(
                InkButton::new(if self.show_log {
                    "hide the log"
                } else {
                    "show the log"
                })
                .flat()
                .on_press(Message::ShowLog)
                .into(),
            );
            row.push(InkButton::new("close").muted().on_press(Message::Close).into());
        }
        f.push(buttons(row))
    }

    // ---- firmware -----------------------------------------------------------------------

    fn firmware_page<'a>(&'a self, mut f: Frame<'a, Message>) -> Frame<'a, Message> {
        if let Some(percent) = self.on_battery_at {
            let power = if percent > 0. {
                format!("On battery, {percent:.0}%. ")
            } else {
                "Not enough power. ".to_owned()
            };
            f = f.push(para(
                format!("{power}Firmware installs only on mains power."),
                Ink::Text,
            ));
            f = f.push(para("It stays in the list. Nothing was changed.", Ink::Subtle));
            return f.push(buttons([InkButton::new("close")
                .muted()
                .on_press(Message::Go(Page::Firmware))
                .into()]));
        }
        let devices = self.devices();
        let mut rows = Column::new().spacing(2).width(Length::Fill);
        for (at, d) in devices.iter().enumerate() {
            let (said, ink) = device_note(d);
            rows = rows.push(
                ListRow::new(d.name.clone())
                    .meta(d.version.clone())
                    .push(caption(said).ink(ink))
                    .selected(at == self.at)
                    .on_press(Message::Select(at)),
            );
        }
        f = f.push(container(scroll(rows)).max_height(240));
        let Some(d) = devices.get(self.at) else {
            return f.push(buttons([InkButton::new("back")
                .muted()
                .on_press(Message::Back)
                .into()]));
        };
        f = f.push(hr());
        if let Some(up) = &d.upgrade {
            let mut head = format!("now {} · new {}", d.version, up.version);
            if let Some(t) = up.released {
                head.push_str(&format!(" · released {}", logic::day(t)));
            }
            f = f.push(para(head, Ink::Foam));
            f = f.push(para(
                format!(
                    "from {}{}",
                    up.from,
                    if up.signed {
                        " · signed, checked"
                    } else {
                        " · not signed"
                    }
                ),
                Ink::Subtle,
            ));
            let mut notes = Column::new().spacing(2).width(Length::Fill);
            for line in &up.notes {
                notes = notes.push(para(format!("· {line}"), Ink::Subtle));
            }
            f = f.push(container(scroll(notes)).max_height(140));
            let mut needs = Vec::new();
            if d.reboot || d.capsule {
                needs.push("it needs a restart".to_owned());
            }
            if let Some(s) = up.seconds {
                needs.push(if s < 90 {
                    "about a minute".to_owned()
                } else {
                    format!("about {} minutes", s.div_ceil(60))
                });
            }
            needs.push("mains power".to_owned());
            f = f.push(para(needs.join(" · "), Ink::Text));
            f = f.push(para("going back: not possible", Ink::Love));
        } else {
            f = f.push(para(format!("{} · {}", d.name, device_note(d).0), Ink::Subtle));
        }
        let mut row: Vec<Element<'a, Message>> = Vec::new();
        if d.staged.is_some() {
            row.push(
                InkButton::new("restart now")
                    .gold()
                    .on_press(Message::Reboot)
                    .into(),
            );
        } else if d.upgrade.is_some() && d.supported {
            row.push(
                InkButton::new("update…")
                    .gold()
                    .disabled(self.busy())
                    .on_press(Message::Device(self.at))
                    .into(),
            );
        }
        row.push(InkButton::new("back").muted().on_press(Message::Back).into());
        f.push(buttons(row))
    }

    /// The consent dialog: the question scrolls where it has to, the answers stay, and the
    /// yes waits for the drawing and for the end to have been on screen. It is drawn from the
    /// question itself, with nothing behind it to click.
    fn question_window<'a>(&'a self, q: &'a Asking) -> Element<'a, Message> {
        let (label, tone) = self.header();
        let mut said = Column::new().spacing(6).width(Length::Fill);
        let (no, yes, skip) = match &q.question {
            Question::App(a) => {
                let (heading, lines, yes) = logic::app_question(a);
                let from = if a.moved.is_some() {
                    format!("{} · {}", a.from, a.origin)
                } else {
                    format!("{} → {} · {} · {}", a.from, a.to, logic::size(a.size), a.origin)
                };
                said = said.push(ListRow::new(a.name.clone()).meta(from));
                said = said.push(para(heading, Ink::Gold));
                if a.moved.is_some() && !a.more.is_empty() {
                    said = said.push(note("The new app may:", Ink::InkMuted));
                }
                for line in lines {
                    said = said.push(para(line, Ink::Text));
                }
                said = said.push(note(
                    "The yes wakes after half a second; enter is skip.",
                    Ink::InkMuted,
                ));
                (format!("skip {}", a.name), yes, "skip")
            }
            Question::Firmware(d) => {
                let version = d.upgrade.as_ref().map_or("", |u| u.version.as_str());
                said = said.push(para("Firmware can't be taken back once you say yes.", Ink::Gold));
                said = said.push(para(format!("Install {version} on {}?", d.name), Ink::Text));
                for (words, warns) in logic::firmware_words(d) {
                    said = said.push(para(words, if warns { Ink::Love } else { Ink::Subtle }));
                }
                said = said.push(note(
                    "The yes wakes after half a second, so a key already on its way can't answer it.",
                    Ink::InkMuted,
                ));
                ("not now".to_owned(), "install", "not now")
            }
        };
        let answers = buttons([
            InkButton::new(no).on_press(Message::No).into(),
            InkButton::new(yes)
                .gold()
                .disabled(!(self.seen && self.consent.arm.ready()))
                .on_press(Message::Yes)
                .into(),
        ]);
        // "enter" says no here, and the dialog takes it for a yes in its hints
        let hints = vec![("esc".into(), skip.into()), ("y".into(), yes.into())];
        let dialog = Frame::new()
            .label(label)
            .tone(tone)
            .width(WIDTH)
            .padding(0.)
            .push(common::asking(
                said,
                answers,
                hints,
                QUESTION,
                self.asked,
                self.seen,
                Message::Seen,
            ));
        common::drawn(dialog, self.asked, Message::Drawn)
    }

    fn flashing_page<'a>(&'a self, mut f: Frame<'a, Message>) -> Frame<'a, Message> {
        let Some(job) = &self.firmware else { return f };
        let version = job
            .device
            .staged
            .clone()
            .or_else(|| job.device.upgrade.as_ref().map(|u| u.version.clone()))
            .unwrap_or_default();
        let mut row: Vec<Element<'a, Message>> = Vec::new();
        match &job.result {
            None => {
                f = f.push(haiiro_iced::progress(
                    format!("{}: {}", job.device.name, job.stage),
                    format!("{:.0}%", job.fraction * 100.),
                    Job::Running(job.fraction),
                ));
                f = f.push(match &job.request {
                    Some(said) => para(said.clone(), Ink::Love),
                    None => para("Don't switch it off or unplug it.", Ink::Gold),
                });
                row.push(InkButton::new("hide").on_press(Message::Close).into());
            }
            Some(Err(why)) => {
                f = f.push(para(why.clone(), Ink::Love));
                if self.show_log {
                    f = f.push(log_box(&job.lines));
                }
                row.push(
                    InkButton::new("show the log")
                        .flat()
                        .on_press(Message::ShowLog)
                        .into(),
                );
                row.push(InkButton::new("close").muted().on_press(Message::Close).into());
            }
            Some(Ok(())) if job.waits_for_restart() => {
                f = f.push(para(
                    format!("Ready. {} takes over at the next restart.", version),
                    Ink::Foam,
                ));
                f = f.push(para("Firmware can't be taken back.", Ink::Subtle));
                f = last_words(f, &job.lines);
                row.push(
                    InkButton::new("restart now")
                        .gold()
                        .on_press(Message::Reboot)
                        .into(),
                );
                row.push(InkButton::new("later").muted().on_press(Message::Close).into());
            }
            Some(Ok(())) => {
                f = f.push(para(format!("{} is on {version}.", job.device.name), Ink::Foam));
                f = last_words(f, &job.lines);
                row.push(InkButton::new("close").muted().on_press(Message::Close).into());
            }
        }
        f.push(buttons(row))
    }

    // ---- update-cakeos ------------------------------------------------------------------

    fn password_page<'a>(&'a self, mut f: Frame<'a, Message>) -> Frame<'a, Message> {
        f = f.push(rich(
            PromptLine::new()
                .at()
                .path("/etc/cakeos")
                .arrow()
                .cmd("sudo update-cakeos")
                .arg(format!("apply --mode {}", self.mode.word()))
                .segments(),
        ));
        f = f.push(para(
            match self.mode {
                Mode::Boot => "CakeOS will download the update and build it. It takes over at the next boot.",
                Mode::Switch => "CakeOS will download the update, build it and switch to it right away.",
            },
            Ink::Text,
        ));
        f = f.push(
            TextInput::new(&self.password)
                .id(PASSWORD_FIELD)
                .secret()
                .prompt("password", "")
                .on_input(|text| Message::Password(text.into()))
                .on_submit(Message::Submit),
        );
        if self.outcome == Outcome::WrongPassword {
            f = f.push(body("sudo: wrong password, try again").ink(Ink::Love));
        }
        f.push(buttons([
            InkButton::new("run")
                .gold()
                .disabled(self.password.is_empty())
                .on_press(Message::Submit)
                .into(),
            InkButton::new("back").muted().on_press(Message::Back).into(),
        ]))
    }

    fn progress_page<'a>(&'a self, mut f: Frame<'a, Message>) -> Frame<'a, Message> {
        let started = self.applying || !self.log.lines.is_empty();
        let build = self.log.build_started();
        let activate = self.outcome == Outcome::Ok || self.log.rebuild_done();
        f = f.push(
            Row::new()
                .spacing(8)
                .push(chip("sync", started))
                .push(chip("build", build))
                .push(chip("activate", activate)),
        );
        if self.outcome == Outcome::Failed {
            f = f.push(para(self.result_line.clone(), Ink::Love));
        } else {
            let (total, done) = (self.log.drv_total(), self.log.drv_done());
            let (count, job) = if self.outcome == Outcome::Ok {
                ("done".to_owned(), Job::Done)
            } else if total > 0 {
                (
                    format!("{done} / {total} drvs"),
                    Job::Running(done as f32 / total as f32),
                )
            } else {
                (String::new(), Job::Running(0.))
            };
            f = f.push(haiiro_iced::progress(self.result_line.clone(), count, job));
        }
        f = f.push(log_box(&self.log.lines));
        if self.applying {
            f = f.push(caption("Hiding this window does not stop the update.").ink(Ink::InkMuted));
        }
        let mut row: Vec<Element<'a, Message>> = Vec::new();
        if self.outcome == Outcome::Ok && self.apply_mode == Mode::Boot {
            row.push(
                InkButton::new("reboot now")
                    .gold()
                    .on_press(Message::Reboot)
                    .into(),
            );
        }
        if self.outcome == Outcome::Failed {
            row.push(
                InkButton::new("try again")
                    .gold()
                    .on_press(Message::TryAgain)
                    .into(),
            );
        }
        row.push(
            InkButton::new(if self.applying { "hide" } else { "close" })
                .muted()
                .on_press(Message::Close)
                .into(),
        );
        f.push(buttons(row))
    }
}

fn log_box<'a>(log: &'a [String]) -> Element<'a, Message> {
    let mut lines = Column::new().spacing(2).width(Length::Fill);
    for l in log {
        let ink = if l.starts_with("==> ") {
            Ink::Foam
        } else if l.starts_with("!!! ") || l.starts_with("error:") {
            Ink::Love
        } else {
            Ink::InkMuted
        };
        let said = crate::services::updates::text::plain(l, 400);
        lines = lines.push(text(Role::Code, said).ink(ink).wrap().width(Length::Fill));
    }
    deco(scroll(lines).anchor_bottom())
        .width(Length::Fill)
        .height(220)
        .padding(8)
        .under(|r, b| draw::rect(r, b, Ink::Base))
        .into()
}

/// `30 min`, `2 h`: how long until `then`.
fn until(then: i64, now: i64) -> String {
    let s = (then - now).max(0);
    if s < 60 {
        "a moment".into()
    } else if s < 90 * 60 {
        format!("{} min", (s + 59) / 60)
    } else {
        format!("{} h", (s + 1800) / 3600)
    }
}

/// Discover is an option for finding new apps, where it is installed.
fn has_discover() -> bool {
    static THERE: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *THERE.get_or_init(|| {
        std::env::split_paths(&crate::services::updates::run::path())
            .any(|d| d.join("plasma-discover").is_file())
    })
}
