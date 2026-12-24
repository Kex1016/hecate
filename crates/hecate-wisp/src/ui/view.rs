//! The window: the header, the page, the prompt and status lines, and what floats over them.

use haiiro_iced::iced::widget::{Row as IRow, Space, column, container, mouse_area, row, stack};
use haiiro_iced::iced::{Alignment, Background, Element, Length, Padding};
use haiiro_iced::tokens::{Ink, Role};
use haiiro_iced::{Seg, badge, card, hint, keycap, rich, rich_role, seg, swipes, text};

use hecate_sysinfo::Process;

use super::prompt::{Menu, Prompt};
use super::{App, Message};
use crate::config::Page;
use crate::fmt;
use crate::keys::SECTION;
use crate::table::{Column, Group, Line, Mode, Row};

pub const HEADER: f32 = 28.;
pub const STATUS: f32 = 28.;
pub const HEAD_ROW: f32 = 22.;
pub const ROW: f32 = 18.;
pub const PAD: f32 = 10.;
/// The details pane, when there is room.
pub const PANE: f32 = 380.;
/// The window width under which the details pane is left out.
pub const PANE_FROM: f32 = 1000.;

pub fn ch() -> f32 {
    Role::Code.ch()
}

/// How many process rows fit under the header and the table's head.
pub fn rows_in(height: f32, prompt: bool) -> usize {
    let used = HEADER + STATUS + HEAD_ROW + 2. * PAD + if prompt { STATUS } else { 0. };
    (((height - used) / ROW).floor() as isize).max(1) as usize
}

pub fn fill<'a>(content: impl Into<Element<'a, Message>>, ink: Ink) -> container::Container<'a, Message> {
    container(content).style(move |_| container::Style {
        background: Some(Background::Color(ink.color())),
        ..container::Style::default()
    })
}

pub fn rule<'a>(ink: Ink) -> Element<'a, Message> {
    fill("", ink).width(Length::Fill).height(1.).into()
}

pub fn vrule<'a>() -> Element<'a, Message> {
    fill("", Ink::InkHairline).width(1.).height(Length::Fill).into()
}

/// A line of dense text.
pub fn code<'a>(segs: Vec<Seg>) -> Element<'a, Message> {
    rich_role(Role::Code, segs)
}

impl App {
    pub fn keymap_ref(&self) -> &hecate_keys::Keymap {
        &self.keymap
    }

    pub fn view(&self) -> Element<'_, Message> {
        let body: Element<'_, Message> = match self.page {
            Page::Overview => self.overview_view(),
            Page::Processes => self.processes_view(),
        };
        let mut bottom = column![];
        if let Some(p) = &self.prompt {
            bottom = bottom.push(self.prompt_view(p));
        }
        bottom = bottom.push(self.status_view());
        let root: Element<'_, Message> = column![self.header_view(), body, bottom].into();
        let root = fill(root, Ink::Base).width(Length::Fill).height(Length::Fill);
        let mut layers: Vec<Element<'_, Message>> = vec![root.into()];
        if self.help {
            layers.push(self.help_view());
        }
        stack(layers).into()
    }

    fn header_view(&self) -> Element<'_, Message> {
        let up = std::fs::read_to_string("/proc/uptime")
            .ok()
            .and_then(|t| t.split_whitespace().next().and_then(|s| s.parse::<f64>().ok()))
            .map(fmt::uptime)
            .unwrap_or_default();
        let mut segs = vec![
            seg("@ ", Ink::Love),
            seg(self.host.clone(), Ink::Foam),
            seg(" » ", Ink::Rose),
            seg("wisp", Ink::Gold),
            seg(format!(" up {up}"), Ink::Muted),
        ];
        if let Some(l) = self.snap.cpu.as_ref().and_then(|c| c.load_avg) {
            segs.push(seg(
                format!("  ·  load {:.2} {:.2} {:.2}", l[0], l[1], l[2]),
                Ink::Muted,
            ));
        }
        let tab = |n: u8, name: &str, page: Page| {
            let on = self.page == page;
            let label = fill(
                rich::<Message>([seg(
                    format!(" {n} {name} "),
                    if on { Ink::Base } else { Ink::Muted },
                )]),
                if on { Ink::Pine } else { Ink::Surface },
            )
            .padding(Padding::from([4., 0.]))
            .height(HEADER);
            mouse_area(label).on_press(Message::Page(page))
        };
        fill(
            row![
                container(rich::<Message>(segs))
                    .padding(Padding::from([5., PAD]))
                    .width(Length::Fill),
                tab(1, "overview", Page::Overview),
                tab(2, "processes", Page::Processes),
            ],
            Ink::Surface,
        )
        .width(Length::Fill)
        .height(HEADER)
        .into()
    }

    fn status_view(&self) -> Element<'_, Message> {
        let (mode, left): (String, Vec<Seg>) = match self.page {
            Page::Overview => (
                "NOR".into(),
                vec![
                    seg(
                        format!("every {} s", self.config.interval.clamp(0.5, 10.)),
                        Ink::Text,
                    ),
                    seg(
                        "  gold from 70%, love from 90%, as in the bar's meters",
                        Ink::Muted,
                    ),
                ],
            ),
            Page::Processes => {
                let n = self.procs().len();
                let units = self
                    .procs()
                    .iter()
                    .filter_map(|p| p.unit.as_ref().map(|u| &u.name))
                    .collect::<std::collections::HashSet<_>>()
                    .len();
                let mut l = vec![seg(self.layout.mode.word().to_owned(), Ink::Text)];
                l.push(seg(format!("  {n} processes"), Ink::Muted));
                if self.layout.mode == Mode::Unit {
                    l.push(seg(format!(" · {units} units"), Ink::Muted));
                }
                if !self.filter.is_empty() {
                    l.push(seg(format!("  filter {}", self.filter), Ink::Gold));
                }
                if !self.marks.is_empty() {
                    l.push(seg(format!("  {} marked", self.marks.len()), Ink::Gold));
                }
                if self.cursor.follow {
                    l.push(seg("  following", Ink::Foam));
                }
                (self.layout.mode.badge().into(), l)
            }
        };
        let mut left = left;
        if let Some(n) = &self.notice {
            left = vec![seg(n.text.clone(), if n.ok { Ink::Foam } else { Ink::Love })];
        } else if let Some(d) = self.diagnostics.first() {
            left = vec![seg(fmt::fit(d, 90), Ink::Gold)];
        }
        let hints: Vec<Element<'_, Message>> = match self.page {
            Page::Overview => vec![
                hint("b", "hide a box"),
                hint("v", "game overlay"),
                hint("~", "keys"),
            ],
            Page::Processes => vec![
                hint("t", "list / tree / by unit"),
                hint("/", "filter"),
                hint("F", "follow"),
                hint("K", "signal"),
                hint("n", "nice"),
                hint("~", "keys"),
            ],
        };
        let mut hint_row = IRow::new().spacing(14.).align_y(Alignment::Center);
        if let Some(kind) = self.pad {
            // gamepad mode reached the window (the shell's pad route): the pad's hints
            hint_row = hint_row.push(haiiro_iced::pad::hints::<Message>(
                &super::pad::hints(self.pad_ctx()),
                kind,
            ));
        } else {
            for h in hints {
                hint_row = hint_row.push(h);
            }
        }
        let position = if self.page == Page::Processes && !self.lines.is_empty() {
            Some(format!("{}/{}", self.cursor.index + 1, self.lines.len()))
        } else {
            None
        };
        let mut r = row![
            container(badge(mode, Ink::Foam)).padding(Padding::from([0., 2.])),
            container(rich_role::<Message>(Role::Code, left)).width(Length::Fill),
            hint_row,
        ]
        .spacing(12.)
        .align_y(Alignment::Center);
        if let Some(p) = position {
            r = r.push(text(Role::Code, p).ink(Ink::Subtle));
        }
        fill(
            container(r).padding(Padding::from([0., PAD])).center_y(STATUS),
            Ink::Surface,
        )
        .width(Length::Fill)
        .height(STATUS)
        .into()
    }

    fn prompt_view<'a>(&'a self, p: &'a Prompt) -> Element<'a, Message> {
        let cursor = seg("▌", Ink::Text);
        let (segs, tone, keys): (Vec<Seg>, Ink, Vec<(&str, &str)>) = match p {
            Prompt::Filter => (
                vec![
                    seg("filter ", Ink::Gold),
                    seg(self.filter.clone(), Ink::Text),
                    cursor,
                    seg("  name, user, unit or pid", Ink::Muted),
                ],
                Ink::Gold,
                vec![("enter", "apply"), ("esc", "clear")],
            ),
            Prompt::Nice {
                label,
                text,
                privileged,
                ..
            } => {
                let mut v = vec![
                    seg("renice ", Ink::Gold),
                    seg(label.clone(), Ink::Text),
                    seg(" to ", Ink::Text),
                    seg(format!("[{text}"), Ink::Foam),
                    cursor,
                    seg("]", Ink::Foam),
                ];
                if *privileged {
                    v.push(seg("  as root", Ink::Gold));
                    v.push(seg(
                        "  raising priority and other users' processes ask for your password",
                        Ink::Muted,
                    ));
                } else {
                    v.push(seg("  -20 to 19, lower runs first", Ink::Muted));
                }
                (v, Ink::Gold, vec![("enter", "set"), ("esc", "cancel")])
            }
            Prompt::Io {
                label,
                text,
                privileged,
                ..
            } => {
                let mut v = vec![
                    seg("io ", Ink::Gold),
                    seg(label.clone(), Ink::Text),
                    seg(" to ", Ink::Text),
                    seg(format!("[{text}"), Ink::Foam),
                    cursor,
                    seg("]", Ink::Foam),
                    seg("  realtime, best-effort or idle, then 0 to 7", Ink::Muted),
                ];
                if *privileged {
                    v.push(seg("  other users' processes ask for your password", Ink::Muted));
                }
                (v, Ink::Gold, vec![("enter", "set"), ("esc", "cancel")])
            }
            Prompt::Weights { unit, text, .. } => (
                vec![
                    seg("weights of ", Ink::Gold),
                    seg(unit.clone(), Ink::Foam),
                    seg(format!("  [{text}"), Ink::Foam),
                    cursor,
                    seg("]", Ink::Foam),
                    seg("  cpu, then io (1 to 10000)", Ink::Muted),
                ],
                Ink::Gold,
                vec![("enter", "set"), ("esc", "cancel")],
            ),
            Prompt::Confirm { text, because, .. } => (
                vec![
                    seg(text.clone(), Ink::Love),
                    seg(format!("  {because}"), Ink::Muted),
                ],
                Ink::Love,
                vec![("y", "yes"), ("esc", "no")],
            ),
        };
        let mut hints = IRow::new().spacing(14.).align_y(Alignment::Center);
        for (k, d) in keys {
            hints = hints.push(hint(k, d));
        }
        column![
            rule(tone),
            fill(
                container(
                    row![
                        container(rich_role::<Message>(Role::Code, segs)).width(Length::Fill),
                        hints
                    ]
                    .align_y(Alignment::Center)
                    .spacing(12.),
                )
                .padding(Padding::from([0., PAD]))
                .center_y(STATUS),
                Ink::Base,
            )
            .width(Length::Fill)
            .height(STATUS),
        ]
        .into()
    }

    // ── the processes page ───────────────────────────────────────────────────────────────

    /// The width of the details pane, none when the window is narrow.
    fn pane_width(&self) -> f32 {
        if self.size.width >= PANE_FROM { PANE } else { 0. }
    }

    /// The columns of the list, in cells: the name takes what is left.
    fn widths(&self) -> Widths {
        let room = self.size.width - self.pane_width() - 2. * PAD;
        let total = (room / ch()).floor().max(40.) as usize;
        let by_unit = self.layout.mode == Mode::Unit;
        let unit = if by_unit { 0 } else { 22 };
        let fixed =
            2 + 7 + 1 + 1 + 9 + 1 + 6 + 1 + 7 + 1 + 5 + 1 + 9 + 1 + 4 + if unit > 0 { unit + 1 } else { 0 };
        Widths {
            name: total.saturating_sub(fixed).max(12),
            unit,
        }
    }

    fn head_row(&self, w: &Widths) -> Element<'_, Message> {
        let col = |c: Column, n: usize, right: bool| {
            let on = self.layout.sort == c;
            let arrow = if on {
                if self.layout.desc { " ↓" } else { " ↑" }
            } else {
                ""
            };
            let label = format!("{}{arrow}", c.word().to_uppercase());
            let s = if right {
                fmt::pad_left(&label, n)
            } else {
                fmt::pad(&label, n)
            };
            seg(s, if on { Ink::Text } else { Ink::InkMuted })
        };
        let mut segs = vec![
            seg("  ", Ink::Muted),
            col(Column::Pid, 7, true),
            seg(" ", Ink::Muted),
        ];
        if w.unit > 0 {
            segs.push(col(Column::Name, w.name, false));
            segs.push(seg(" ", Ink::Muted));
            segs.push(col(Column::Unit, w.unit, false));
        } else {
            segs.push(seg(fmt::pad("UNIT › PROCESS", w.name), Ink::InkMuted));
        }
        for (c, n, right) in [
            (Column::User, 9, false),
            (Column::Cpu, 6, true),
            (Column::Mem, 7, true),
            (Column::Gpu, 5, true),
            (Column::Io, 9, true),
            (Column::Nice, 4, true),
        ] {
            segs.push(seg(" ", Ink::Muted));
            segs.push(col(c, n, right));
        }
        column![
            container(code(segs))
                .padding(Padding::from([3., PAD]))
                .height(HEAD_ROW),
            rule(Ink::InkHairline),
        ]
        .into()
    }

    fn user_of(&self, p: &Process) -> (String, Ink) {
        let name = self.users().name(p.uid);
        let ink = if p.uid == 0 { Ink::Gold } else { Ink::Muted };
        (name, ink)
    }

    fn proc_segs(&self, r: &Row, w: &Widths) -> Vec<Seg> {
        let p = &self.procs()[r.index];
        let marked = self.marks.contains(&(p.pid, p.start_time));
        let (user, user_ink) = self.user_of(p);
        let name_ink = if r.dim { Ink::Muted } else { Ink::Text };
        let room = w.name.saturating_sub(haiiro_iced::text::cells(&r.trail));
        let mut segs = vec![
            seg(if marked { "● " } else { "  " }, Ink::Gold),
            seg(fmt::pad_left(&p.pid.to_string(), 7), Ink::Subtle),
            seg(" ", Ink::Muted),
            seg(r.trail.clone(), Ink::InkMuted),
            seg(fmt::pad(&p.name, room), name_ink),
        ];
        if w.unit > 0 {
            let u = p.unit.as_ref().map(|u| u.name.as_str()).unwrap_or("");
            segs.push(seg(" ", Ink::Muted));
            segs.push(seg(fmt::pad(u, w.unit), Ink::Foam));
        }
        segs.extend(self.number_segs(
            &user,
            user_ink,
            p.cpu,
            p.rss,
            p.gpu.as_ref().map(|g| g.busy),
            p.io.map(|i| i.read_bps + i.write_bps),
            Some(p.nice),
        ));
        segs
    }

    fn group_segs(&self, g: &Group, w: &Widths) -> Vec<Seg> {
        let root = g.unit.as_ref().is_none_or(|u| u.user.is_none());
        let (user, user_ink) = match g.unit.as_ref().and_then(|u| u.user) {
            Some(uid) => (self.users().name(uid), Ink::Muted),
            None => ("root".to_owned(), Ink::Gold),
        };
        let arrow = if g.open { "▼ " } else { "▶ " };
        let mut name = vec![seg(arrow, Ink::Gold)];
        let unit_ink = if root { Ink::Gold } else { Ink::Foam };
        let count = if g.open {
            String::new()
        } else {
            format!(" {}", g.procs)
        };
        let room = w.name + if w.unit > 0 { 1 + w.unit } else { 0 };
        let shown = fmt::fit(&g.name, room.saturating_sub(2 + count.len()));
        let used = 2 + haiiro_iced::text::cells(&shown) + count.len();
        name.push(seg(shown, unit_ink));
        name.push(seg(count, Ink::Muted));
        name.push(seg(" ".repeat(room.saturating_sub(used)), Ink::Muted));
        let mut segs = vec![
            seg("  ", Ink::Muted),
            seg(fmt::pad_left("", 7), Ink::Subtle),
            seg(" ", Ink::Muted),
        ];
        segs.extend(name);
        segs.extend(self.number_segs(
            &user,
            user_ink,
            g.cpu,
            g.rss,
            (g.gpu > 0.).then_some(g.gpu),
            (g.io > 0.).then_some(g.io),
            None,
        ));
        segs
    }

    #[allow(clippy::too_many_arguments)]
    fn number_segs(
        &self,
        user: &str,
        user_ink: Ink,
        cpu: f32,
        rss: u64,
        gpu: Option<f32>,
        io: Option<f64>,
        nice: Option<i32>,
    ) -> Vec<Seg> {
        let gpu_text = gpu
            .filter(|g| *g >= 0.005)
            .map(|g| format!("{:.0}", g * 100.))
            .unwrap_or_default();
        let gpu_ink = fmt::tone(gpu.unwrap_or(0.));
        let io_text = io.map(fmt::rate_short).filter(|t| t != "0").unwrap_or_default();
        let nice_text = nice.map(|n| n.to_string()).unwrap_or_default();
        vec![
            seg(" ", Ink::Muted),
            seg(fmt::pad(user, 9), user_ink),
            seg(" ", Ink::Muted),
            seg(fmt::pad_left(&fmt::share(cpu), 6), fmt::tone(cpu)),
            seg(" ", Ink::Muted),
            seg(fmt::pad_left(&fmt::kib(rss), 7), Ink::Text),
            seg(" ", Ink::Muted),
            seg(fmt::pad_left(&gpu_text, 5), gpu_ink),
            seg(" ", Ink::Muted),
            seg(fmt::pad_left(&io_text, 9), Ink::Iris),
            seg(" ", Ink::Muted),
            seg(
                fmt::pad_left(&nice_text, 4),
                if nice.is_some_and(|n| n < 0) {
                    Ink::Gold
                } else {
                    Ink::Subtle
                },
            ),
        ]
    }

    fn processes_view(&self) -> Element<'_, Message> {
        let w = self.widths();
        let rows = self.rows();
        let mut list = column![];
        for (i, line) in self.lines.iter().enumerate().skip(self.cursor.top).take(rows) {
            let segs = match line {
                Line::Proc(r) => self.proc_segs(r, &w),
                Line::Group(g) => self.group_segs(g, &w),
            };
            let on = i == self.cursor.index;
            let el = fill(
                container(code(segs))
                    .padding(Padding::from([1., PAD]))
                    .height(ROW),
                if on { Ink::Overlay } else { Ink::Base },
            )
            .width(Length::Fill);
            list = list.push(card(line.sel(&self.snap.processes), el).on_press(Message::Click(i)));
        }
        if self.lines.is_empty() {
            list = list.push(
                container(text(Role::Code, "nothing matches").ink(Ink::Muted))
                    .padding(Padding::from([8., PAD])),
            );
        }
        let table = column![self.head_row(&w), list].width(Length::Fill);
        let mut body = IRow::new().push(swipes(
            container(table).width(Length::Fill).height(Length::Fill),
            ROW,
            Message::Swipe,
        ));
        if self.pane_width() > 0. {
            body = body.push(vrule()).push(self.pane_view());
        }
        let body: Element<'_, Message> = body.height(Length::Fill).into();
        match &self.menu {
            Some(m) => {
                let y = HEADER
                    + HEAD_ROW
                    + 8.
                    + (self.cursor.index.saturating_sub(self.cursor.top) as f32 + 1.) * ROW;
                let y = y.min((self.size.height - 320.).max(HEADER));
                let x = 12. * ch() + 2. * PAD;
                stack![
                    body,
                    container(self.menu_view(m)).padding(Padding {
                        top: y,
                        left: x,
                        ..Padding::ZERO
                    })
                ]
                .into()
            }
            None => body,
        }
    }

    pub fn menu_view<'a>(&'a self, m: &'a Menu) -> Element<'a, Message> {
        let mut items = column![].spacing(0);
        for (i, it) in m.items.iter().enumerate() {
            if it.rule {
                items = items.push(rule(Ink::InkHairline));
            }
            let on = i == m.cursor;
            let mut label = vec![];
            if let Some(c) = it.checked {
                label.push(seg(if c { "✓ " } else { "  " }, Ink::Foam));
            } else {
                label.push(seg(if on { "» " } else { "  " }, Ink::Rose));
            }
            label.push(seg(it.label.clone(), if it.love { Ink::Love } else { Ink::Text }));
            if !it.meta.is_empty() {
                label.push(seg(format!(" {}", it.meta), Ink::Muted));
            }
            let mut caps = IRow::new().spacing(4.);
            for (k, _) in &it.keys {
                caps = caps.push(keycap(k.to_string()));
            }
            let line = row![
                container(rich_role::<Message>(Role::Code, label)).width(Length::Fill),
                caps
            ]
            .align_y(Alignment::Center)
            .spacing(24.);
            items = items.push(
                fill(
                    container(line)
                        .padding(Padding::from([3., 8.]))
                        .width(Length::Fill),
                    if on { Ink::Overlay } else { Ink::Surface },
                )
                .width(Length::Fill),
            );
        }
        let width = 640.;
        container(column![
            container(text(Role::Label, m.title.to_uppercase()).ink(Ink::InkMuted))
                .padding(Padding::from([6., 8.])),
            items
        ])
        .width(width)
        .style(|_| container::Style {
            background: Some(Background::Color(Ink::Surface.color())),
            border: haiiro_iced::iced::Border {
                color: Ink::Text.color(),
                width: 1.,
                radius: 0.into(),
            },
            ..Default::default()
        })
        .into()
    }

    fn help_view(&self) -> Element<'_, Message> {
        let entries = self.keymap_ref().help(SECTION);
        let half = entries.len().div_ceil(2);
        let col = |chunk: &[hecate_keys::HelpEntry]| {
            let mut c = column![].spacing(2);
            for e in chunk {
                c = c.push(code(vec![
                    seg(fmt::pad(&e.keys, 10), Ink::Gold),
                    seg(e.desc.clone(), Ink::Text),
                ]));
            }
            c
        };
        let frame = haiiro_iced::frame::<Message>("wisp: keys")
            .padding(Padding::from([16., 20.]))
            .gap(10.)
            .push(row![
                col(&entries[..half]),
                Space::new().width(40.),
                col(&entries[half..])
            ])
            .foot(hint("~", "close"));
        container(frame).center(Length::Fill).into()
    }
}

/// The widths of the list's columns in cells.
pub struct Widths {
    pub name: usize,
    /// 0 in the tree by unit, where the groups say it.
    pub unit: usize,
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use haiiro_iced::testing::Ui;
    use hecate_sysinfo::Snapshot;

    use super::*;
    use crate::config::Dirs;
    use crate::ui::Start;

    #[tokio::test]
    async fn a_finger_taps_a_process_and_scrolls_the_list() {
        let d = tempfile::tempdir().unwrap();
        let start = Start {
            page: Some(Page::Processes),
            mode: Some(Mode::List),
            filter: None,
        };
        let dirs = Dirs {
            config: d.path().into(),
            state: d.path().into(),
        };
        let (mut app, _) = App::with_dirs(start, dirs);
        let processes = (1..60)
            .map(|pid| Process {
                pid,
                name: format!("proc{pid}"),
                ..Process::default()
            })
            .collect();
        let _ = app.update(Message::Sampled(Some(Arc::new(Snapshot {
            processes,
            ..Snapshot::default()
        }))));
        let _ = app.update(Message::Resized(haiiro_iced::iced::Size::new(400., 200.)));
        let said = |steps: &[(char, f32, f32)]| {
            let mut ui = Ui::new(app.processes_view());
            format!("{:?}", ui.touches(0, steps))
        };
        assert_eq!(said(&[('d', 60., 50.)]), "[]");
        assert_eq!(said(&[('d', 60., 50.), ('u', 60., 50.)]), "[Click(1)]");
        // 90px are five rows
        let swipe = [
            ('d', 60., 160.),
            ('m', 60., 106.),
            ('m', 60., 70.),
            ('u', 60., 70.),
        ];
        assert_eq!(said(&swipe), "[Swipe(3), Swipe(2)]");
    }
}
