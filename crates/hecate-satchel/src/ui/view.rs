//! The window: the header (where you are, the tabs), the columns, the status line or the
//! prompt, and what floats over them (which-key hints, the help, the spot, menus).

use std::collections::HashSet;

use haiiro_iced::iced::widget::{Row as IRow, Space, column, container, mouse_area, row, stack};
use haiiro_iced::iced::{Background, Element, Length, Padding};
use haiiro_iced::tokens::Ink;
use haiiro_iced::{rich, seg};

use hecate_satchel::core::archive;
use hecate_satchel::core::vfs::Loc;

use super::list::{self, Col, Marks};
use super::model::Folder;
use super::nav::{HEADER, STATUS};
use super::prompt::{InputFor, Prompt};
use super::{App, Message, fmt, hints, prompt};
use crate::preview::{self, Shown};

fn fill<'a>(content: impl Into<Element<'a, Message>>, ink: Ink) -> container::Container<'a, Message> {
    container(content).style(move |_| container::Style {
        background: Some(Background::Color(ink.color())),
        ..container::Style::default()
    })
}

fn rule<'a>(vertical: bool) -> Element<'a, Message> {
    let c = fill("", Ink::InkHairline);
    if vertical {
        c.width(1.).height(Length::Fill).into()
    } else {
        c.width(Length::Fill).height(1.).into()
    }
}

impl App {
    pub fn view(&self) -> Element<'_, Message> {
        let body = self.body_view();
        let bottom: Element<'_, Message> = match (&self.prompt, self.chooser_view()) {
            (Some(p), Some(c)) => column![prompt::rule(), prompt::view(p), c].into(),
            (Some(p), None) => column![prompt::rule(), prompt::view(p)].into(),
            (None, Some(c)) => c,
            (None, None) => self.status_view(),
        };
        let mut root = column![self.header_view(), body, bottom];
        if let (Some(hints), Some(kind)) = (self.osk_hints(), self.pad) {
            let strip = fill(haiiro_iced::pad::hints::<Message>(&hints, kind), Ink::Surface);
            let strip = strip.width(Length::Fill).height(STATUS);
            root = root.push(strip.padding(Padding::from([4., 8.])));
        }
        // the shell's keyboard covers the rest
        let room = self.osk_room(self.bottom());
        if room > 0. {
            root = root.push(fill("", Ink::Surface).width(Length::Fill).height(room));
        }
        let root: Element<'_, Message> = root.into();
        let root = match &self.menu {
            Some(m) => m.view(root, self.size),
            None => root,
        };
        hecate_scry::host(&[&self.scry], root)
    }

    fn header_view(&self) -> Element<'_, Message> {
        let t = self.tab();
        let path = fmt::tilde(&archive::display(&t.cwd));
        let mut segs = vec![
            seg("@ ", Ink::Love),
            seg(fmt::fit_left(&path, 80), Ink::Foam),
            seg(" »", Ink::Rose),
        ];
        if let Some(f) = self.current()
            && f.filter.is_some()
        {
            let typed = match &self.prompt {
                Some(Prompt::Input {
                    purpose: InputFor::Filter { .. },
                    line,
                    ..
                }) => line.text.clone(),
                _ => String::new(),
            };
            segs.push(seg(format!("  filter {typed}"), Ink::Gold));
        }
        if let Some(s) = &t.search {
            let state = match &s.done {
                Some(d) if d.truncated => format!("{} found, stopped", fmt::grouped(d.matched)),
                Some(d) => format!("{} found", fmt::grouped(d.matched)),
                None => format!("{} so far...", s.folder.len()),
            };
            let what = if s.content { "contents" } else { "names" };
            segs.push(seg(format!("  search {what}: {}  ", s.query), Ink::Gold));
            segs.push(seg(state, Ink::Muted));
        }
        let mut tabs = IRow::new();
        if self.tabs.len() > 1 {
            for (i, tab) in self.tabs.iter().enumerate() {
                let on = i == self.active;
                let label = fill(
                    rich::<Message>([seg(
                        format!(" {} {} ", i + 1, fmt::fit(&tab.label(), 16)),
                        if on { Ink::Text } else { Ink::Muted },
                    )]),
                    if on { Ink::Overlay } else { Ink::Surface },
                )
                .padding(Padding::from([4., 0.]))
                .height(HEADER);
                tabs = tabs.push(mouse_area(label).on_press(Message::TabClick(i)));
            }
        }
        fill(
            row![
                container(rich::<Message>(segs))
                    .padding(Padding::from([4., 8.]))
                    .width(Length::Fill),
                tabs
            ],
            Ink::Surface,
        )
        .width(Length::Fill)
        .height(HEADER)
        .into()
    }

    fn marks_fn(&self) -> (impl Fn(&Loc) -> Marks + '_, bool) {
        let t = self.tab();
        let mut visual: HashSet<Loc> = HashSet::new();
        let mut unset = false;
        if let (Some(range), Some((_, u)), Some(f)) = (t.visual_range(), t.visual, self.current()) {
            unset = u;
            for i in range {
                if let Some(l) = f.loc_of(i) {
                    visual.insert(l);
                }
            }
        }
        let yanked: HashSet<&Loc> = self
            .yank
            .as_ref()
            .map(|y| y.locs.iter().collect())
            .unwrap_or_default();
        let cut = self.yank.as_ref().is_some_and(|y| y.cut);
        let any = !t.selected.is_empty() || !visual.is_empty();
        let sel = &t.selected;
        // The file chooser's folder mode greys files out.
        let folders_only = self.chooser.as_ref().is_some_and(|c| c.ask.folders());
        let current = self.current();
        (
            move |l: &Loc| {
                let in_visual = visual.contains(l);
                let dimmed = folders_only
                    && l.name()
                        .and_then(|n| current.and_then(|f| f.row(f.index_of(&n.to_os_string())?)))
                        .is_some_and(|r| !r.is_dir());
                Marks {
                    selected: (sel.contains(l) && !(unset && in_visual)) || (in_visual && !unset),
                    yanked: yanked.contains(l) && !cut,
                    cut: yanked.contains(l) && cut,
                    visual: in_visual,
                    dimmed,
                }
            },
            any,
        )
    }

    fn find_text(&self) -> Option<String> {
        match &self.prompt {
            Some(Prompt::Input {
                purpose: InputFor::Find { .. } | InputFor::Filter { .. },
                line,
                ..
            }) => Some(line.text.clone()),
            _ => self.tab().find.as_ref().map(|f| f.text.clone()),
        }
    }

    fn drop_row(&self, col: Col) -> Option<usize> {
        self.drag_in
            .as_ref()
            .filter(|d| d.files)
            .and_then(|d| d.over)
            .filter(|(c, _, _)| *c == col)
            .map(|(_, i, _)| i)
    }

    fn column_view(&self, col: Col) -> Element<'_, Message> {
        let t = self.tab();
        let on = move |m| Message::List(col, m);
        match col {
            Col::Parent if self.chooser.is_some() => self.places_view(),
            Col::Parent => {
                let parent = self.parent_loc();
                let f = parent.as_ref().and_then(|p| self.folders.get(p));
                let name = match &t.cwd {
                    Loc::Archive { archive, inner } if inner.as_os_str().is_empty() => archive.name(),
                    l => l.name(),
                }
                .map(|n| n.to_os_string());
                let cursor = f.and_then(|f| name.as_ref().and_then(|n| f.index_of(n)));
                fill(
                    list::list(f, col, on)
                        .cursor(cursor, t.parent_offset)
                        .row_height(self.row_h)
                        .linemode(hecate_satchel::core::config::Linemode::None)
                        .drop_target(self.drop_row(col)),
                    Ink::Base,
                )
                .into()
            }
            Col::Current | Col::Search => {
                if let Some(s) = &t.search {
                    let empty = match &s.done {
                        Some(_) => "nothing found",
                        None => "searching...",
                    };
                    let (marks, any) = self.marks_fn();
                    return fill(
                        list::list(Some(&s.folder), Col::Search, move |m| {
                            Message::List(Col::Search, m)
                        })
                        .cursor(Some(s.cursor), s.offset)
                        .row_height(self.row_h)
                        .linemode(hecate_satchel::core::config::Linemode::None)
                        .active(true)
                        .marks(marks, any)
                        .empty_text(Some(empty.into())),
                        Ink::Base,
                    )
                    .into();
                }
                let f: Option<&Folder> = self.current();
                let (marks, any) = self.marks_fn();
                let empty = f.and_then(|f| {
                    (f.is_empty() && f.filter.is_some()).then(|| "nothing matches the filter".to_string())
                });
                fill(
                    list::list(f, col, on)
                        .cursor(Some(t.cursor), t.offset)
                        .row_height(self.row_h)
                        .linemode(f.map(|f| f.view.linemode).unwrap_or(self.cfg.mgr.linemode))
                        .active(self.prompt.is_none() || matches!(self.prompt, Some(Prompt::Input { .. })))
                        .markers(true)
                        .marks(marks, any)
                        .drop_target(self.drop_row(col))
                        .find(self.find_text())
                        .empty_text(empty),
                    Ink::Base,
                )
                .into()
            }
            Col::Preview => {
                if let Some(s) = &self.spot {
                    return s.view(self.spot_fields(), self.rows());
                }
                match &self.preview.shown {
                    Shown::Folder(l) => {
                        let f = self.folders.get(l);
                        let cursor = f.and_then(|f| t.cursors.get(l).and_then(|n| f.index_of(n)).or(Some(0)));
                        fill(
                            list::list(f, col, on)
                                .cursor(cursor, t.preview_offset)
                                .row_height(self.row_h)
                                .linemode(hecate_satchel::core::config::Linemode::None)
                                .drop_target(self.drop_row(col)),
                            Ink::Base,
                        )
                        .into()
                    }
                    Shown::Text(ed) => {
                        fill(hecate_scribe::view(ed, Message::Scribe).focused(false), Ink::Base).into()
                    }
                    Shown::Media => self.scry.view().map(Message::Scry),
                    Shown::Pdf(pages) => {
                        let of = |(c, r): &(Col, haiiro_iced::iced::Rectangle)| {
                            (*c == Col::Preview).then(|| r.size())
                        };
                        let room = self.columns().iter().find_map(of).unwrap_or(self.size);
                        let keys = ["seek 5", "seek -5"].map(|run| self.keymap.keys_for("mgr", run));
                        let keys = match keys {
                            [Some(on), Some(back)] => Some(format!("{on} {back}")),
                            _ => None,
                        };
                        pages.view(room, keys)
                    }
                    Shown::Info { row, hex, why } => preview::info_view(row, hex.as_deref(), why.as_deref()),
                    Shown::Loading => fill(
                        container(rich::<Message>([seg("reading...", Ink::Muted)])).padding(12),
                        Ink::Base,
                    )
                    .into(),
                    Shown::Nothing => fill("", Ink::Base).into(),
                }
            }
        }
    }

    fn body_view(&self) -> Element<'_, Message> {
        let cols = self.columns();
        let b = self.body();
        let mut r = IRow::new().height(b.height);
        for (i, (col, rect)) in cols.iter().enumerate() {
            if i > 0 {
                r = r.push(rule(true));
            }
            r = r.push(
                container(self.column_view(*col))
                    .width(rect.width)
                    .height(Length::Fill),
            );
        }
        let mut layers: Vec<Element<'_, Message>> = vec![r.into()];
        if let Some(h) = &self.help {
            layers.push(
                container(hints::help(h, self.rows().max(4)))
                    .width(Length::Fill)
                    .height(Length::Fill)
                    .padding(Padding::from([0., 0.]))
                    .into(),
            );
        }
        if let Some(b) = self.bulk_view() {
            layers.push(container(b).padding(Padding::from([12., 24.])).into());
        }
        if self.task_list.is_some() {
            let left = cols.first().map_or(0., |(_, r)| r.width) * 0.5;
            layers.push(
                column![
                    Space::new().height(48.),
                    container(self.tasks_view()).padding(Padding::from([0., 24.]).left(left)),
                ]
                .into(),
            );
        }
        if matches!(
            &self.prompt,
            Some(prompt::Prompt::Input {
                purpose: prompt::InputFor::Connect { .. },
                ..
            })
        ) {
            layers.push(
                column![
                    Space::new().height(Length::Fill),
                    hints::which_key("", &self.connect_hints, self.size.width)
                ]
                .into(),
            );
        }
        if !self.hints.is_empty() {
            let pending = self
                .pending
                .iter()
                .map(|k| k.to_string())
                .collect::<Vec<_>>()
                .join(" ");
            layers.push(
                column![
                    Space::new().height(Length::Fill),
                    hints::which_key(&pending, &self.hints, self.size.width)
                ]
                .into(),
            );
        }
        stack(layers).width(Length::Fill).height(b.height).into()
    }

    fn status_view(&self) -> Element<'_, Message> {
        let t = self.tab();
        let mode = if let Some((_, true)) = t.visual {
            ("UNS", Ink::Love)
        } else if t.visual.is_some() {
            ("VIS", Ink::Iris)
        } else if self.task_list.is_some() {
            ("TASK", Ink::Foam)
        } else if self.spot.is_some() {
            ("SPOT", Ink::Foam)
        } else if t.search.is_some() {
            ("FIND", Ink::Gold)
        } else if !t.selected.is_empty() {
            ("SEL", Ink::Gold)
        } else {
            ("NOR", Ink::Pine)
        };
        let chip = fill(rich::<Message>([seg(format!(" {} ", mode.0), Ink::Base)]), mode.1)
            .padding(Padding::from([4., 0.]))
            .height(STATUS);
        let mut left = vec![seg("  ", Ink::Muted)];
        if let Some(n) = &self.notice {
            left.push(seg(n.text.clone(), if n.error { Ink::Love } else { Ink::Foam }));
        } else if let Loc::Trash(p) = &t.cwd
            && p.as_os_str().is_empty()
        {
            let n = self.current().map_or(0, |f| f.len());
            left.push(seg(format!("trash {}", fmt::items(n)), Ink::Text));
            if let Some(b) = self.trash_size {
                left.push(seg(format!(" · {}", fmt::size(b)), Ink::Subtle));
            }
            left.push(seg("    r ", Ink::Gold));
            left.push(seg("restore  ", Ink::Muted));
            left.push(seg("D ", Ink::Gold));
            left.push(seg("delete for good  ", Ink::Muted));
            left.push(seg("E ", Ink::Gold));
            left.push(seg("empty the trash", Ink::Muted));
        } else if let Loc::Archive { archive: a, .. } = &t.cwd {
            let name = a.name().map(fmt::name).unwrap_or_default();
            let fmt_name = a
                .name()
                .and_then(hecate_satchel::core::archive::from_name)
                .map(|f| f.ext.trim_start_matches('.').replace('.', " + "))
                .unwrap_or_default();
            let writable = a
                .name()
                .and_then(hecate_satchel::core::archive::from_name)
                .is_some_and(|f| f.write.is_some())
                && matches!(**a, Loc::Local(_));
            left.push(seg(format!("inside {name} "), Ink::Iris));
            left.push(seg(format!("· {fmt_name} · "), Ink::Muted));
            left.push(seg(
                if writable { "writable" } else { "read only" },
                if writable { Ink::Foam } else { Ink::Gold },
            ));
            if let Some(r) = self.cursor_row() {
                left.push(seg(format!("   {}", fmt::size(r.entry.size)), Ink::Subtle));
            }
        } else if let Some(r) = self.cursor_row() {
            let e = &r.entry;
            left.push(seg(fmt::perms(e.mode, e.is_symlink()), Ink::Subtle));
            if !r.is_dir() {
                left.push(seg(format!("  {}", fmt::size(e.size)), Ink::Text));
            }
            left.push(seg(format!("  {}", fmt::short_time(e.mtime)), Ink::Subtle));
            if let Some(l) = &e.link_target {
                left.push(seg(
                    format!("  → {}", fmt::name(l.as_os_str())),
                    if e.is_broken_link() { Ink::Love } else { Ink::Muted },
                ));
            }
        }
        let mut right = Vec::new();
        let running: Vec<_> = self.tasks.values().filter(|t| !super::ops::is_over(t)).collect();
        if let Some(task) = running.first() {
            let pct = if task.bytes_total > 0 {
                format!(" {}%", task.bytes_done * 100 / task.bytes_total.max(1))
            } else {
                String::new()
            };
            let more = if running.len() > 1 {
                format!(" +{}", running.len() - 1)
            } else {
                String::new()
            };
            let eta = task
                .eta
                .map(|d| format!(" {} left", fmt::duration(d)))
                .unwrap_or_default();
            right.push(seg(
                format!("{}{pct}{eta}{more}  ", fmt::fit(&task.title, 32)),
                Ink::Gold,
            ));
        }
        let sel = self.targets_selected_count();
        if sel > 0 {
            right.push(seg(format!("{sel} selected  "), Ink::Gold));
        }
        if let Some(y) = &self.yank {
            right.push(seg(
                format!("{} {}  ", if y.cut { "cut" } else { "yanked" }, y.locs.len()),
                if y.cut { Ink::Love } else { Ink::Foam },
            ));
        }
        // a folder the user can't write: changes here go through the admin helper
        if let Some(dir) = t.cwd.as_local()
            && rustix::fs::access(dir, rustix::fs::Access::WRITE_OK)
                .is_err_and(|e| e == rustix::io::Errno::ACCESS || e == rustix::io::Errno::PERM)
        {
            right.push(seg("root's folder: changes ask for a password  ", Ink::Love));
        }
        if let Some(free) = t.cwd.as_local().and_then(|p| self.free.get(p)) {
            right.push(seg(format!("{} free  ", fmt::size(*free)), Ink::Muted));
        }
        if let Some(s) = &t.search {
            let pos = if s.folder.is_empty() { 0 } else { s.cursor + 1 };
            right.push(seg(format!("{pos}/{} ", s.folder.len()), Ink::Subtle));
        } else if let Some(f) = self.current() {
            let hidden = f.hidden_count();
            let h = if hidden > 0 && f.filter.is_none() && !f.view.show_hidden {
                format!(" ({hidden} hidden)")
            } else {
                String::new()
            };
            let pos = if f.is_empty() { 0 } else { t.cursor + 1 };
            right.push(seg(format!("{pos}/{}{h} ", f.len()), Ink::Subtle));
        }
        fill(
            row![
                chip,
                container(rich::<Message>(left))
                    .padding(Padding::from([4., 0.]))
                    .width(Length::Fill)
                    .clip(true),
                match self.pad {
                    // gamepad mode reached the window (the shell's pad route): the pad's hints
                    Some(kind) => container(haiiro_iced::pad::hints::<Message>(
                        &if self.pad_asking() {
                            crate::pad::menu_hints()
                        } else {
                            crate::pad::hints()
                        },
                        kind,
                    ))
                    .padding(Padding::from([4., 8.])),
                    None => container(rich::<Message>(right)).padding(Padding::from([4., 8.])),
                },
            ],
            Ink::Surface,
        )
        .width(Length::Fill)
        .height(STATUS)
        .into()
    }

    fn targets_selected_count(&self) -> usize {
        let t = self.tab();
        let v = t.visual_range().map_or(0, |r| r.count());
        t.selected.len() + if t.visual.is_some_and(|(_, u)| !u) { v } else { 0 }
    }
}
