//! Wisp's Game Mode overlay: the model of what it shows and what the pad does to it, and the
//! view. Both are plain: the shell's `wisp` panel owns the surface, the sampling and the pad
//! (the shell is the one that owns the pad while a game runs), and calls these.
//!
//! Three states. Hidden is no surface at all (the default). At rest the overlay is a corner of
//! the game's screen, click-through and without the keyboard: CPU and GPU load and temperature,
//! RAM and VRAM, the frame rate when the compositor has one, and the busiest apps. Open, it
//! takes the pad: pick an app, end it (hold X, with the question first), change its priority
//! (Y), move the corner (LB/RB), go back to the game (B).
//!
//! Everything the pad can do is a [`Key`] fed to [`Overlay::press`] and what comes back is an
//! [`Effect`] for the caller to carry out, so it runs without a pad, a surface or a session.

use haiiro_iced::iced::widget::{Row, Space, column, container, row};
use haiiro_iced::iced::{Alignment, Background, Border, Element, Length, Padding};
use haiiro_iced::pad::{Actions, Kind};
use haiiro_iced::tokens::{Ink, Role};
use haiiro_iced::{Seg, frame, rich_role, seg};

use hecate_sysinfo::{Process, Snapshot};

use crate::act::{Request, Signal, Who, danger};
use crate::config::{Corner, Overlay as Settings};
use crate::fmt;
use crate::history::History;
use crate::ui::overview::cpu_sensors;
use crate::widgets::{bar, bar_in, graph_in};

/// How long X is held to end an app.
pub const HOLD: f32 = 0.8;
/// Rows the opened overlay lists.
pub const OPEN_ROWS: usize = 6;
/// Widths of the two states.
pub const REST_WIDTH: f32 = 420.;
pub const OPEN_WIDTH: f32 = 620.;

/// One thing the list shows: an app, which may be many processes.
#[derive(Debug, Clone, PartialEq)]
pub struct Entry {
    pub name: String,
    pub count: usize,
    /// Of one core.
    pub cpu: f32,
    /// KiB.
    pub rss: u64,
    /// Of the busiest process.
    pub nice: i32,
    pub who: Vec<Who>,
    /// Why ending it ends more than itself, for the second question.
    pub danger: Option<&'static str>,
}

/// The name of a unit as people know it: `app-zen-1234.scope` is zen.
pub fn app_name(unit: &str) -> String {
    let mut s = unit;
    for suffix in [".service", ".scope", ".slice"] {
        s = s.strip_suffix(suffix).unwrap_or(s);
    }
    s = s.strip_prefix("app-").unwrap_or(s);
    // a trailing instance id: `-1234`, `-a1b2c3d4e5`
    if let Some((head, tail)) = s.rsplit_once('-')
        && !head.is_empty()
        && (tail.chars().all(|c| c.is_ascii_digit())
            || (tail.len() >= 6
                && tail.chars().all(|c| c.is_ascii_hexdigit())
                && tail.chars().any(|c| c.is_ascii_digit())))
    {
        s = head;
    }
    // flatpak and launcher prefixes: `app-flatpak-org.mozilla.firefox`
    let s = s.strip_prefix("flatpak-").unwrap_or(s);
    s.to_owned()
}

fn grouped(unit: &str) -> bool {
    !(unit.starts_with("session-")
        || unit.starts_with("user@")
        || unit.ends_with(".slice")
        || unit == "init.scope")
}

/// The apps, the busiest first: processes of one unit are one app, the others one each by
/// name. Kernel threads are not apps.
pub fn entries(snap: &Snapshot, own_pid: u32) -> Vec<Entry> {
    let mut out: Vec<(String, Vec<&Process>)> = Vec::new();
    for p in snap.processes.iter().filter(|p| !p.kernel) {
        let key = match p.unit.as_ref().map(|u| u.name.as_str()) {
            Some(u) if grouped(u) => app_name(u),
            _ => p.name.clone(),
        };
        match out.iter_mut().find(|(k, _)| *k == key) {
            Some((_, v)) => v.push(p),
            None => out.push((key, vec![p])),
        }
    }
    let mut entries: Vec<Entry> = out
        .into_iter()
        .map(|(name, ps)| {
            let busiest = ps
                .iter()
                .max_by(|a, b| a.cpu.total_cmp(&b.cpu))
                .copied()
                .unwrap_or(ps[0]);
            Entry {
                name,
                count: ps.len(),
                cpu: ps.iter().map(|p| p.cpu).sum(),
                rss: ps.iter().map(|p| p.rss).sum(),
                nice: busiest.nice,
                who: ps.iter().map(|p| Who::from(*p)).collect(),
                danger: ps.iter().find_map(|p| danger(p, own_pid)),
            }
        })
        .collect();
    entries.sort_by(|a, b| {
        b.cpu
            .total_cmp(&a.cpu)
            .then(b.rss.cmp(&a.rss))
            .then(a.name.cmp(&b.name))
    });
    entries
}

/// What the pad can press.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Key {
    Up,
    Down,
    Left,
    Right,
    A,
    B,
    X,
    Y,
    /// LB: the corner to the left.
    Prev,
    /// RB: the corner to the right.
    Next,
}

/// What the caller does after a key or a tick.
#[derive(Debug, Clone, PartialEq)]
pub enum Effect {
    None,
    /// Give the pad back: the overlay goes to rest.
    Rest,
    Corner(Corner),
    /// Do this, then say `.1` on the overlay.
    Run(Request, String),
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Page {
    Rest,
    List,
    /// Ending the selected app. `stage` 1 is the second question, for what ends the desktop.
    Ask {
        stage: u8,
        held: f32,
        holding: bool,
    },
    Priority {
        nice: i32,
    },
}

#[derive(Debug, Clone)]
pub struct Overlay {
    pub page: Page,
    pub corner: Corner,
    /// Rows at rest.
    pub rest_rows: usize,
    entries: Vec<Entry>,
    selected: usize,
    /// The app the selection is on, to keep it there when the order changes.
    key: Option<String>,
    pub notice: Option<String>,
}

impl Overlay {
    pub fn new(s: &Settings) -> Overlay {
        Overlay {
            page: Page::Rest,
            corner: s.corner,
            rest_rows: s.processes.clamp(1, 8),
            entries: Vec::new(),
            selected: 0,
            key: None,
            notice: None,
        }
    }

    pub fn is_open(&self) -> bool {
        !matches!(self.page, Page::Rest)
    }

    pub fn width(&self) -> f32 {
        if self.is_open() { OPEN_WIDTH } else { REST_WIDTH }
    }

    pub fn open(&mut self) {
        if !self.is_open() {
            self.page = Page::List;
            self.notice = None;
        }
    }

    pub fn rest(&mut self) {
        self.page = Page::Rest;
    }

    /// How many rows are listed now.
    pub fn rows(&self) -> usize {
        let n = if self.is_open() { OPEN_ROWS } else { self.rest_rows };
        n.min(self.entries.len())
    }

    pub fn entries(&self) -> &[Entry] {
        &self.entries[..self.rows()]
    }

    pub fn selected(&self) -> Option<&Entry> {
        self.entries().get(self.selected)
    }

    pub fn selected_index(&self) -> usize {
        self.selected
    }

    /// A new sample: the list, with the selection kept on its app while that is still listed.
    pub fn set_entries(&mut self, entries: Vec<Entry>) {
        self.entries = entries;
        let n = self.rows();
        if let Some(k) = &self.key
            && let Some(i) = self.entries[..n].iter().position(|e| &e.name == k)
        {
            self.selected = i;
        } else {
            self.selected = self.selected.min(n.saturating_sub(1));
            self.key = self.selected().map(|e| e.name.clone());
            // what was being asked about is gone (it ended, or fell off the list)
            if matches!(self.page, Page::Ask { .. } | Page::Priority { .. }) {
                self.page = Page::List;
            }
        }
    }

    fn select(&mut self, i: usize) {
        self.selected = i;
        self.key = self.selected().map(|e| e.name.clone());
    }

    pub fn press(&mut self, key: Key) -> Effect {
        match self.page {
            Page::Rest => Effect::None,
            Page::List => match key {
                Key::Up => {
                    self.select(self.selected.saturating_sub(1));
                    Effect::None
                }
                Key::Down => {
                    self.select((self.selected + 1).min(self.rows().saturating_sub(1)));
                    Effect::None
                }
                Key::X | Key::A if self.selected().is_some() => {
                    self.notice = None;
                    self.page = Page::Ask {
                        stage: 0,
                        held: 0.,
                        // A only asks; X is the one that is held
                        holding: key == Key::X,
                    };
                    Effect::None
                }
                Key::Y => {
                    if let Some(e) = self.selected() {
                        self.page = Page::Priority { nice: e.nice };
                    }
                    Effect::None
                }
                Key::Prev => {
                    self.corner = prev(self.corner);
                    Effect::Corner(self.corner)
                }
                Key::Next => {
                    self.corner = self.corner.next();
                    Effect::Corner(self.corner)
                }
                Key::B => {
                    self.page = Page::Rest;
                    Effect::Rest
                }
                _ => Effect::None,
            },
            Page::Ask { stage, .. } => match key {
                Key::X => {
                    self.page = Page::Ask {
                        stage,
                        held: 0.,
                        holding: true,
                    };
                    Effect::None
                }
                Key::B => {
                    self.page = Page::List;
                    Effect::None
                }
                _ => Effect::None,
            },
            Page::Priority { nice } => match key {
                Key::Left | Key::Up => {
                    self.page = Page::Priority {
                        nice: (nice - 1).max(-20),
                    };
                    Effect::None
                }
                Key::Right | Key::Down => {
                    self.page = Page::Priority {
                        nice: (nice + 1).min(19),
                    };
                    Effect::None
                }
                Key::A => {
                    self.page = Page::List;
                    match self.selected() {
                        Some(e) if e.nice != nice => Effect::Run(
                            Request::Nice {
                                who: e.who.clone(),
                                nice,
                            },
                            format!("{} is at nice {nice}", e.name),
                        ),
                        _ => Effect::None,
                    }
                }
                Key::B => {
                    self.page = Page::List;
                    Effect::None
                }
                _ => Effect::None,
            },
        }
    }

    pub fn release(&mut self, key: Key) {
        if let (Key::X, Page::Ask { stage, .. }) = (key, self.page) {
            self.page = Page::Ask {
                stage,
                held: 0.,
                holding: false,
            };
        }
    }

    /// Time passed (seconds): a held X fills the ring, and a full ring ends the app.
    pub fn tick(&mut self, dt: f32) -> Effect {
        let Page::Ask {
            stage,
            held,
            holding: true,
        } = self.page
        else {
            return Effect::None;
        };
        let held = held + dt;
        if held < HOLD {
            self.page = Page::Ask {
                stage,
                held,
                holding: true,
            };
            return Effect::None;
        }
        let Some(e) = self.selected().cloned() else {
            self.page = Page::List;
            return Effect::None;
        };
        if e.danger.is_some() && stage == 0 {
            // the second question; X has to be let go and held again
            self.page = Page::Ask {
                stage: 1,
                held: 0.,
                holding: false,
            };
            return Effect::None;
        }
        self.page = Page::List;
        Effect::Run(
            Request::Signal {
                who: e.who,
                signal: Signal::Term,
            },
            format!("{} was asked to end", e.name),
        )
    }

    /// Whether the caller should tick (an X is being held).
    pub fn ticking(&self) -> bool {
        matches!(self.page, Page::Ask { holding: true, .. })
    }

    /// The hints for the pad in use.
    pub fn actions(&self) -> Actions {
        match self.page {
            Page::Rest => Actions::new(),
            Page::List => Actions::new()
                .moves("process")
                .x("end")
                .y("priority")
                .tabs("corner")
                .b("back to the game"),
            Page::Ask { .. } => Actions::new().x("hold to end").b("no"),
            Page::Priority { .. } => Actions::new().moves("nice").a("set").b("back"),
        }
    }
}

fn prev(c: Corner) -> Corner {
    c.next().next().next()
}

/// The overlay's own frame rate and frame time, from the compositor's count.
fn fps_segs(fps: Option<f64>) -> Vec<Seg> {
    match fps {
        Some(f) if f > 0.5 => vec![
            seg(format!("{f:.0}"), Ink::Foam),
            seg(" fps", Ink::Muted),
            seg(format!(" · {:.1} ms", 1000. / f), Ink::Muted),
        ],
        _ => vec![seg("fps unknown", Ink::Muted)],
    }
}

fn code<'a, M: 'a>(segs: Vec<Seg>) -> Element<'a, M> {
    rich_role(Role::Code, segs)
}

fn meter<'a, M: 'a>(
    name: &str,
    fraction: f32,
    value: Vec<Seg>,
    extra: Vec<Seg>,
    ink: Option<Ink>,
) -> Element<'a, M> {
    let track = match ink {
        Some(i) => bar_in(fraction, i),
        None => bar(fraction),
    };
    row![
        code(vec![seg(fmt::pad(name, 5), Ink::Muted)]),
        container(track).width(130.),
        code(value),
        Space::new().width(Length::Fill),
        code(extra),
    ]
    .spacing(8.)
    .align_y(Alignment::Center)
    .into()
}

fn tinted<'a, M: 'a>(content: impl Into<Element<'a, M>>, bg: Ink, border: Option<Ink>) -> Element<'a, M> {
    container(content)
        .width(Length::Fill)
        .style(move |_| container::Style {
            background: Some(Background::Color(bg.color())),
            border: Border {
                color: border.map_or(bg.color(), Ink::color),
                width: if border.is_some() { 2. } else { 0. },
                radius: 0.into(),
            },
            ..Default::default()
        })
        .into()
}

fn meters<'a, M: 'a>(snap: &Snapshot) -> Vec<Element<'a, M>> {
    let mut v = Vec::new();
    let (cpu_temp, _, _) = cpu_sensors(snap);
    let load = snap.cpu.as_ref().map_or(0., |c| c.load as f32);
    v.push(meter(
        "cpu",
        load,
        vec![seg(fmt::percent(load), fmt::tone(load))],
        cpu_temp
            .map(|t| vec![seg(format!("{t:.0}°"), fmt::temp_ink(t))])
            .unwrap_or_default(),
        None,
    ));
    if let Some(g) = snap.gpus.first() {
        let busy = g.busy.unwrap_or(0.);
        let temp = g.temp_edge.or(g.temp_hotspot);
        v.push(meter(
            "gpu",
            busy,
            vec![seg(fmt::percent(busy), fmt::tone(busy))],
            temp.map(|t| vec![seg(format!("{t:.0}°"), fmt::temp_ink(t))])
                .unwrap_or_default(),
            None,
        ));
    }
    if let Some(m) = &snap.memory {
        let f = m.used as f32 / m.total.max(1) as f32;
        v.push(meter(
            "ram",
            f,
            vec![seg(
                format!("{} / {}", fmt::kib(m.used), fmt::kib(m.total)),
                Ink::Text,
            )],
            vec![],
            None,
        ));
    }
    if let Some(g) = snap.gpus.first()
        && let (Some(u), Some(t)) = (g.vram_used, g.vram_total)
    {
        v.push(meter(
            "vram",
            u as f32 / t.max(1) as f32,
            vec![seg(
                format!("{} / {}", fmt::size(u as f64), fmt::size(t as f64)),
                Ink::Text,
            )],
            vec![],
            Some(Ink::Gold),
        ));
    }
    v
}

fn entry_row<'a, M: 'a>(e: &Entry, on: bool) -> Element<'a, M> {
    let mut name = vec![seg(fmt::fit(&e.name, 24), Ink::Text)];
    if e.count > 1 {
        name.push(seg(format!(" · {} processes", e.count), Ink::Muted));
    }
    let line = row![
        code(name),
        Space::new().width(Length::Fill),
        code(vec![seg(fmt::pad_left(&fmt::share(e.cpu), 6), fmt::tone(e.cpu))]),
        code(vec![seg(fmt::pad_left(&fmt::kib(e.rss), 8), Ink::Text)]),
    ]
    .spacing(16.)
    .align_y(Alignment::Center);
    let cell = container(line).padding(Padding::from([5., 12.]));
    if on {
        tinted(cell, Ink::Overlay, Some(Ink::Rose))
    } else {
        tinted(cell, Ink::Surface, None)
    }
}

fn ask_line<'a, M: 'a>(o: &Overlay) -> Option<Element<'a, M>> {
    let e = o.selected()?;
    let body: Row<'a, M> = match o.page {
        Page::Ask { stage, held, .. } => {
            let text = if stage == 0 {
                vec![
                    seg("end ", Ink::Text),
                    seg(e.name.clone(), Ink::Iris),
                    seg("? it can save first", Ink::Muted),
                ]
            } else {
                vec![
                    seg("really? ", Ink::Love),
                    seg(e.danger.unwrap_or("").to_owned(), Ink::Text),
                ]
            };
            row![
                code(text),
                Space::new().width(Length::Fill),
                code(vec![seg("hold X to end ", Ink::Muted)]),
                container(bar_in((held / HOLD).clamp(0., 1.), Ink::Love)).width(80.),
            ]
        }
        Page::Priority { nice } => {
            let word = match nice.cmp(&e.nice) {
                std::cmp::Ordering::Less => "more of the machine",
                std::cmp::Ordering::Greater => "less of the machine",
                std::cmp::Ordering::Equal => "as it is",
            };
            row![code(vec![
                seg(e.name.clone(), Ink::Iris),
                seg(" nice ", Ink::Muted),
                seg(format!("{nice}"), Ink::Gold),
                seg(format!("  {word}"), Ink::Muted),
            ]),]
        }
        _ => return None,
    }
    .spacing(12.)
    .align_y(Alignment::Center);
    Some(tinted(
        container(body).padding(Padding::from([8., 12.])),
        Ink::Surface,
        Some(Ink::Love),
    ))
}

/// The overlay, at rest or open. `fps` is the focused window's frame rate from the compositor.
pub fn view<'a, M: 'a>(
    o: &'a Overlay,
    snap: &'a Snapshot,
    history: &'a History,
    fps: Option<f64>,
    kind: Kind,
) -> Element<'a, M> {
    let open = o.is_open();
    let mut head = Row::new().align_y(Alignment::Center);
    head = head.push(code(if open {
        vec![
            seg("wisp", Ink::Text),
            seg(" · the game keeps running", Ink::Muted),
        ]
    } else {
        vec![seg("wisp", Ink::Muted)]
    }));
    head = head
        .push(Space::new().width(Length::Fill))
        .push(rich_role(Role::Body, fps_segs(fps)));
    let mut body = column![head].spacing(8.);
    if open {
        let top = history.fps.iter().copied().fold(30., f32::max);
        let values: Vec<f32> = history
            .fps
            .iter()
            .map(|v| (*v / top.max(1.) / 1.1).clamp(0., 1.))
            .collect();
        body = body.push(graph_in(values, 28., Ink::Pine));
    }
    let mut ms = column![].spacing(6.);
    for m in meters(snap) {
        ms = ms.push(m);
    }
    body = body.push(ms);
    body = body.push(
        container(Space::new().height(1.))
            .width(Length::Fill)
            .style(|_| container::Style {
                background: Some(Background::Color(Ink::Subtle.color())),
                ..Default::default()
            }),
    );
    let mut list = column![].spacing(4.);
    for (i, e) in o.entries().iter().enumerate() {
        list = list.push(entry_row(e, open && i == o.selected_index()));
    }
    if o.entries().is_empty() {
        list = list.push(code(vec![seg("nothing is busy", Ink::Muted)]));
    }
    body = body.push(list);
    if let Some(line) = ask_line(o) {
        body = body.push(line);
    } else if let Some(n) = &o.notice {
        body = body.push(code(vec![seg(n.clone(), Ink::Subtle)]));
    }
    if open {
        body = body.push(haiiro_iced::pad::hints(&o.actions(), kind));
        let f = frame::<M>("wisp")
            .padding(Padding::from([12., 14.]))
            .gap(8.)
            .width(OPEN_WIDTH)
            .push(body);
        f.into()
    } else {
        container(body)
            .padding(Padding::from([10., 14.]))
            .width(REST_WIDTH)
            .style(|_| container::Style {
                background: Some(Background::Color(Ink::Surface.color())),
                ..Default::default()
            })
            .into()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use hecate_sysinfo::{Unit, UnitKind};

    fn who(pid: u32) -> Who {
        Who {
            pid,
            start_time: 1,
            uid: 1000,
            name: format!("p{pid}"),
        }
    }

    fn entry(name: &str, nice: i32, danger: Option<&'static str>) -> Entry {
        Entry {
            name: name.into(),
            count: 1,
            cpu: 0.1,
            rss: 10,
            nice,
            who: vec![who(7)],
            danger,
        }
    }

    fn overlay(entries: Vec<Entry>) -> Overlay {
        let mut o = Overlay::new(&Settings::default());
        o.set_entries(entries);
        o
    }

    #[test]
    fn units_read_as_apps() {
        assert_eq!(app_name("app-zen-1234.scope"), "zen");
        assert_eq!(
            app_name("app-flatpak-org.mozilla.firefox-a1b2c3d4.scope"),
            "org.mozilla.firefox"
        );
        assert_eq!(app_name("hecate-shell.service"), "hecate-shell");
        assert_eq!(app_name("pipewire.service"), "pipewire");
        assert_eq!(app_name("app-steam@abc.service"), "steam@abc");
    }

    #[test]
    fn processes_of_a_unit_are_one_app() {
        let unit = |n: &str| Unit {
            name: n.into(),
            kind: UnitKind::Scope,
            user: Some(1000),
            cgroup: String::new(),
        };
        let mut snap = Snapshot::default();
        for (pid, name, cpu, u) in [
            (10, "zen", 0.05, Some("app-zen-1.scope")),
            (11, "zen-content", 0.02, Some("app-zen-1.scope")),
            (12, "deepwell", 0.4, None),
            (13, "bash", 0.0, Some("session-3.scope")),
        ] {
            let mut p = Process {
                pid,
                name: name.into(),
                cpu,
                ..Default::default()
            };
            p.unit = u.map(unit);
            snap.processes.push(p);
        }
        let e = entries(&snap, 1);
        assert_eq!(
            e.iter().map(|e| e.name.as_str()).collect::<Vec<_>>(),
            ["deepwell", "zen", "bash"]
        );
        assert_eq!(e[1].count, 2);
        assert!((e[1].cpu - 0.07).abs() < 1e-6);
    }

    #[test]
    fn the_pad_moves_and_goes_back() {
        let mut o = overlay(vec![entry("a", 0, None), entry("b", 0, None)]);
        assert_eq!(o.press(Key::Down), Effect::None, "at rest the pad does nothing");
        assert_eq!(o.selected_index(), 0);
        o.open();
        o.press(Key::Down);
        assert_eq!(o.selected().unwrap().name, "b");
        o.press(Key::Down);
        assert_eq!(o.selected().unwrap().name, "b", "stops at the last row");
        assert_eq!(o.press(Key::B), Effect::Rest);
        assert!(!o.is_open());
    }

    #[test]
    fn the_selection_follows_its_app() {
        let mut o = overlay(vec![entry("a", 0, None), entry("b", 0, None)]);
        o.open();
        o.press(Key::Down);
        o.set_entries(vec![entry("b", 0, None), entry("a", 0, None)]);
        assert_eq!(o.selected().unwrap().name, "b");
        assert_eq!(o.selected_index(), 0);
    }

    #[test]
    fn ending_takes_a_held_x() {
        let mut o = overlay(vec![entry("zen", 0, None)]);
        o.open();
        o.press(Key::A);
        assert!(!o.ticking(), "A asks, it does not hold");
        assert_eq!(o.tick(5.), Effect::None);
        o.press(Key::X);
        assert!(o.ticking());
        assert_eq!(o.tick(0.5), Effect::None);
        o.release(Key::X);
        assert_eq!(
            o.page,
            Page::Ask {
                stage: 0,
                held: 0.,
                holding: false
            },
            "letting go starts over"
        );
        o.press(Key::X);
        assert_eq!(o.tick(0.5), Effect::None);
        let Effect::Run(Request::Signal { signal, who }, note) = o.tick(0.5) else {
            panic!("a full ring ends it");
        };
        assert_eq!((signal, who.len()), (Signal::Term, 1));
        assert!(note.contains("zen"));
        assert_eq!(o.page, Page::List);
    }

    #[test]
    fn the_desktop_asks_twice() {
        let mut o = overlay(vec![entry("hecate", 0, Some("this is your desktop"))]);
        o.open();
        o.press(Key::X);
        assert_eq!(o.tick(1.), Effect::None);
        assert_eq!(
            o.page,
            Page::Ask {
                stage: 1,
                held: 0.,
                holding: false
            }
        );
        assert_eq!(o.tick(1.), Effect::None, "X is not held any more");
        o.press(Key::X);
        assert!(matches!(o.tick(1.), Effect::Run(..)));
    }

    #[test]
    fn b_says_no() {
        let mut o = overlay(vec![entry("zen", 0, None)]);
        o.open();
        o.press(Key::X);
        o.press(Key::B);
        assert_eq!(o.page, Page::List);
        assert!(!o.ticking());
    }

    #[test]
    fn priority_steps_and_applies() {
        let mut o = overlay(vec![entry("zen", 0, None)]);
        o.open();
        o.press(Key::Y);
        o.press(Key::Right);
        o.press(Key::Right);
        assert_eq!(o.page, Page::Priority { nice: 2 });
        let Effect::Run(Request::Nice { nice, .. }, _) = o.press(Key::A) else {
            panic!("A applies");
        };
        assert_eq!(nice, 2);
        o.press(Key::Y);
        assert_eq!(o.press(Key::A), Effect::None, "no change, nothing to do");
        o.press(Key::Y);
        for _ in 0..30 {
            o.press(Key::Left);
        }
        assert_eq!(o.page, Page::Priority { nice: -20 });
    }

    #[test]
    fn the_corner_goes_round_both_ways() {
        let mut o = overlay(vec![]);
        o.open();
        let start = o.corner;
        for _ in 0..4 {
            o.press(Key::Next);
        }
        assert_eq!(o.corner, start);
        assert_eq!(o.press(Key::Prev), Effect::Corner(prev(start)));
    }

    #[test]
    fn what_was_asked_about_ending_clears_the_question() {
        let mut o = overlay(vec![entry("zen", 0, None)]);
        o.open();
        o.press(Key::X);
        o.set_entries(vec![entry("other", 0, None)]);
        assert_eq!(o.page, Page::List);
    }
}
