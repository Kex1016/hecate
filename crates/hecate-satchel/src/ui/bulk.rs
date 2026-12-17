//! Bulk rename (the SatchelRename board): `r` on a selection opens Scribe's editor widget in
//! edit mode with one name per line, the way yazi hands the list to `$EDITOR`, without leaving
//! the window. The right side shows what will change; nothing is renamed while a name clashes.
//! `:w` (or Ctrl+S) applies as one task that one `u` undoes, `:q` leaves.

use std::ffi::OsString;
use std::path::PathBuf;

use haiiro_iced::iced::widget::{Column, Space, column, container, row};
use haiiro_iced::iced::{Background, Border, Element, Length, Padding, Task};
use haiiro_iced::tokens::Ink;
use haiiro_iced::{rich, seg};

use hecate_satchel::core::ops::bulk::{self, BulkRename, Plan};
use hecate_satchel::core::tasks::Job;
use hecate_satchel::core::vfs::Loc;
use hecate_scribe::widget::Document;
use hecate_scribe::{Editor, Event as EdEvent, Input, Keys};

use super::prompt::{InputFor, Prompt};
use super::{App, Message, fmt};

/// The app commands the editor hands back here.
const HOST: &[&str] = &["command", "write", "quit"];

pub struct Bulk {
    pub dir: PathBuf,
    pub olds: Vec<OsString>,
    pub shown: Vec<String>,
    pub editor: Editor,
    pub plan: Result<Plan, String>,
}

fn keys() -> &'static Keys {
    static K: std::sync::OnceLock<Keys> = std::sync::OnceLock::new();
    K.get_or_init(|| Keys::load(&[], HOST))
}

impl App {
    /// `r` with more than one file: the editor with their names.
    pub fn open_bulk(&mut self, targets: Vec<Loc>) {
        if self.tab().search.is_some() {
            self.say("bulk rename works in one folder: leave the search first", false);
            return;
        }
        let Some(dir) = self.tab().cwd.as_local().map(PathBuf::from) else {
            self.say("only files on disk can be renamed here", false);
            return;
        };
        let olds: Vec<OsString> = targets
            .iter()
            .filter_map(|l| l.as_local())
            .filter(|p| p.parent() == Some(dir.as_path()))
            .filter_map(|p| p.file_name().map(|n| n.to_os_string()))
            .collect();
        if olds.len() != targets.len() {
            self.say("bulk rename works on files of this folder", false);
            return;
        }
        let shown: Vec<String> = olds.iter().map(|n| fmt::name(n)).collect();
        let mut editor = Editor::new(Document::from_text(&bulk::text_of(&shown)), keys());
        editor.set_syntax("plain");
        let mut b = Bulk {
            dir,
            olds,
            shown,
            editor,
            plan: Err(String::new()),
        };
        self.replan(&mut b);
        self.bulk = Some(b);
    }

    fn replan(&self, b: &mut Bulk) {
        let taken = |n: &std::ffi::OsStr| {
            self.current()
                .map(|f| f.rows.iter().any(|r| r.name() == n))
                .unwrap_or(false)
                || b.dir.join(n).symlink_metadata().is_ok()
        };
        b.plan = bulk::plan(&b.olds, &b.shown, &b.editor.text(), taken);
    }

    /// Input for the editor.
    pub fn bulk_input(&mut self, i: Input) -> Task<Message> {
        let Some(mut b) = self.bulk.take() else {
            return Task::none();
        };
        let up = b.editor.update(i);
        let mut changed = false;
        let mut after = Vec::new();
        for e in up.events {
            match e {
                EdEvent::Changed => changed = true,
                EdEvent::Command(a) => after.push(a.name),
                _ => {}
            }
        }
        if changed {
            self.replan(&mut b);
        }
        self.bulk = Some(b);
        let mut t = vec![up.task.map(Message::Bulk)];
        for name in after {
            t.push(self.bulk_command(&name));
        }
        Task::batch(t)
    }

    /// `write`, `quit` or a typed `:` line (`w`, `q`, `wq`, `x`, `q!`).
    pub fn bulk_command(&mut self, name: &str) -> Task<Message> {
        match name.trim() {
            "command" => {
                self.prompt = Some(Prompt::input(InputFor::BulkCommand, ""));
            }
            "write" | "w" => {
                self.apply_bulk(false);
            }
            "wq" | "x" => {
                self.apply_bulk(true);
            }
            "quit" | "q" | "q!" => {
                self.bulk = None;
            }
            "" => {}
            other => self.say(
                format!(":{other} isn't a bulk rename command (w applies, q leaves)"),
                true,
            ),
        }
        Task::none()
    }

    /// Applies the plan when nothing clashes; the editor closes once the task is queued.
    fn apply_bulk(&mut self, _and_quit: bool) {
        let Some(b) = &self.bulk else { return };
        let plan = match &b.plan {
            Ok(p) => p,
            Err(e) => {
                let e = e.clone();
                self.say(e, true);
                return;
            }
        };
        let Some(pairs) = plan.pairs() else {
            let n = plan.clashes();
            self.say(
                format!(
                    "{n} {} first: nothing is renamed while a name clashes",
                    if n == 1 { "clash to fix" } else { "clashes to fix" }
                ),
                true,
            );
            return;
        };
        if pairs.is_empty() {
            self.bulk = None;
            self.say("no names changed", false);
            return;
        }
        let n = pairs.len();
        let dir = b.dir.clone();
        self.submit(Job::Custom(Box::new(BulkRename { dir, pairs })));
        self.bulk = None;
        let t = self.tab_mut();
        t.selected.clear();
        t.visual = None;
        self.say(format!("renaming {n} files (one u undoes all {n})"), false);
    }

    /// The editor on the left, what will change on the right.
    pub fn bulk_view(&self) -> Option<Element<'_, Message>> {
        let b = self.bulk.as_ref()?;
        let st = b.editor.status();
        let editing = self.prompt.is_none();
        let left_head = rich::<Message>([
            seg("rename ", Ink::Gold),
            seg(format!("{} files", b.olds.len()), Ink::Text),
            seg(" · one name per line · the editor's keys", Ink::Muted),
        ]);
        let mode_ink = match st.mode {
            hecate_scribe::Mode::Insert => Ink::Gold,
            hecate_scribe::Mode::Normal => Ink::Pine,
            _ => Ink::Iris,
        };
        let left_foot = row![
            container(rich::<Message>([seg(
                format!(" {} ", st.mode.short()),
                Ink::Base
            )]))
            .style(move |_| container::Style {
                background: Some(Background::Color(mode_ink.color())),
                ..container::Style::default()
            }),
            rich::<Message>([seg(format!("  {}:{}", st.line + 1, st.col + 1), Ink::Subtle)]),
            Space::new().width(Length::Fill),
            rich::<Message>([
                seg("esc ", Ink::Gold),
                seg("normal  ", Ink::Muted),
                seg(":w ", Ink::Gold),
                seg("apply  ", Ink::Muted),
                seg(":q ", Ink::Gold),
                seg("leave", Ink::Muted),
            ]),
        ];
        let left = column![
            left_head,
            container(hecate_scribe::view(&b.editor, Message::Bulk).focused(editing))
                .height(Length::Fill)
                .padding(Padding::from([6., 0.])),
            left_foot,
        ];

        let mut right = Column::new().spacing(2);
        match &b.plan {
            Err(e) => {
                right = right.push(rich::<Message>([seg("what will change", Ink::Text)]));
                right = right.push(rich::<Message>([seg(e.clone(), Ink::Love)]));
            }
            Ok(p) => {
                let mut head = vec![
                    seg("what will change", Ink::Text),
                    seg(format!(" · {} renames", p.renames()), Ink::Muted),
                ];
                if p.clashes() > 0 {
                    head.push(seg(" · ", Ink::Muted));
                    head.push(seg(
                        format!(
                            "{} {}",
                            p.clashes(),
                            if p.clashes() == 1 { "clash" } else { "clashes" }
                        ),
                        Ink::Love,
                    ));
                }
                right =
                    right.push(container(rich::<Message>(head)).padding(Padding::from([0., 0.]).bottom(6.)));
                let rows = self.rows().saturating_sub(6).max(4);
                for c in p.changes.iter().take(rows) {
                    let from = fmt::name(&c.from);
                    let to = fmt::name(&c.to);
                    let line = if !c.renames() {
                        rich::<Message>([seg(format!("{from}  (stays)"), Ink::Muted)])
                    } else {
                        rich::<Message>([
                            seg(from, Ink::Subtle),
                            seg(" → ", Ink::Muted),
                            seg(to, if c.clash.is_some() { Ink::Love } else { Ink::Text }),
                        ])
                    };
                    let why = c
                        .clash
                        .map(|k| rich::<Message>([seg(k.describe(), Ink::Love)]))
                        .unwrap_or_else(|| rich::<Message>([seg("", Ink::Muted)]));
                    let clash = c.clash.is_some();
                    right = right.push(
                        container(row![line, Space::new().width(Length::Fill), why])
                            .padding(Padding::from([2., 6.]))
                            .style(move |_| container::Style {
                                border: Border {
                                    color: if clash {
                                        Ink::Love.color()
                                    } else {
                                        Ink::Surface.color()
                                    },
                                    width: if clash { 1. } else { 0. },
                                    radius: 0.into(),
                                },
                                ..container::Style::default()
                            }),
                    );
                }
                if p.changes.len() > rows {
                    right = right.push(rich::<Message>([seg(
                        format!("and {} more", p.changes.len() - rows),
                        Ink::Muted,
                    )]));
                }
            }
        }
        let note = rich::<Message>([seg(
            format!(
                "Nothing is renamed until there is no clash. It applies as one task, and one u undoes all {}.",
                b.olds.len()
            ),
            Ink::Subtle,
        )]);
        let right = column![right, Space::new().height(Length::Fill), note];
        Some(
            container(row![
                container(left).width(Length::FillPortion(1)).padding(12),
                container("")
                    .width(1.)
                    .height(Length::Fill)
                    .style(|_| container::Style {
                        background: Some(Background::Color(Ink::InkHairline.color())),
                        ..container::Style::default()
                    }),
                container(right).width(Length::FillPortion(1)).padding(12),
            ])
            .width(Length::Fill)
            .height(Length::Fill)
            .style(|_| container::Style {
                background: Some(Background::Color(Ink::Surface.color())),
                border: Border {
                    color: Ink::Pine.color(),
                    width: 1.,
                    radius: 0.into(),
                },
                ..container::Style::default()
            })
            .into(),
        )
    }
}
