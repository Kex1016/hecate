//! Drawing (ScribeNormal, ScribeInsert, ScribeFind, ScribeNix boards): the header with the
//! tabs at its right, the Nix store bar, the text, the root and check bars, the questions, the
//! find prompt, and the status line (or the `:` line in its place).

use haiiro_iced::iced::widget::{
    Column, Row as IRow, Space, column, container, mouse_area, row, stack, text,
};
use haiiro_iced::iced::{self, Alignment, Background, Border, Element, Length, Padding};
use haiiro_iced::text::Seg;
use haiiro_iced::tokens::Ink;
use haiiro_iced::tokens::Role;
use haiiro_iced::{fonts, keycap, pad as kpad, seg};

use crate::widget::{self, Mode};

use super::check::Report;
use super::prompt::{Field, Find, Line, Prompt};
use super::tab::{Access, Tab};
use super::{App, Bar, Message, pad};

/// The header's and the status line's height.
pub const HEADER: f32 = 24.;
pub const STATUS: f32 = 24.;
/// A bar's height.
const BAR: f32 = 28.;

fn fill<'a>(content: impl Into<Element<'a, Message>>, ink: Ink) -> container::Container<'a, Message> {
    container(content).style(move |_| container::Style {
        background: Some(Background::Color(ink.color())),
        ..container::Style::default()
    })
}

/// The kit's `rich` on one line: a bar or a status line never wraps (a long option name or path
/// runs under the buttons and is clipped there).
fn rich<'a, M: 'a>(segs: impl IntoIterator<Item = impl Into<Seg>>) -> Element<'a, M> {
    use haiiro_iced::iced::advanced::text as core_text;
    use haiiro_iced::iced::widget::{rich_text, span};
    let role = Role::Body;
    let spans: Vec<_> = segs
        .into_iter()
        .map(|s| {
            let s: Seg = s.into();
            span::<(), iced::Font>(s.text).color_maybe(s.ink.map(Ink::color))
        })
        .collect();
    rich_text(spans)
        .font(fonts::MONO)
        .size(role.size())
        .line_height(core_text::LineHeight::Absolute(iced::Pixels(role.line_box())))
        .wrapping(core_text::Wrapping::None)
        .into()
}

fn rule<'a>() -> Element<'a, Message> {
    fill(Space::new(), Ink::InkHairline)
        .width(Length::Fill)
        .height(1.)
        .into()
}

/// A bar's button: words and their key on a filled block.
fn button<'a>(label: &str, key: &str, ink: Ink, on: Bar) -> Element<'a, Message> {
    let fg = match ink {
        Ink::HighlightMed | Ink::HighlightHigh | Ink::Overlay => Ink::Text,
        _ => Ink::Base,
    };
    let block = fill(
        rich::<Message>([seg(format!(" {label} "), fg), seg(format!("{key} "), fg)]),
        ink,
    )
    .padding(Padding::from([2., 0.]));
    mouse_area(block)
        .on_press(Message::Bar(on))
        .interaction(iced::mouse::Interaction::Pointer)
        .into()
}

/// A bar under (or over) the text: a stripe in its ink, the words, buttons at the right.
fn bar<'a>(
    stripe: Ink,
    words: Element<'a, Message>,
    buttons: Vec<Element<'a, Message>>,
) -> Element<'a, Message> {
    let mut right = IRow::new().spacing(8).align_y(Alignment::Center);
    for b in buttons {
        right = right.push(b);
    }
    fill(
        row![
            fill(Space::new(), stripe).width(2.).height(Length::Fill),
            container(words)
                .padding(Padding::from([0., 12.]))
                .width(Length::Fill)
                .height(Length::Fill)
                .align_y(Alignment::Center)
                .clip(true),
            container(right)
                .padding(Padding::from([0., 8.]))
                .height(Length::Fill)
                .align_y(Alignment::Center),
        ],
        Ink::HighlightLow,
    )
    .width(Length::Fill)
    .height(BAR)
    .into()
}

/// A typed line with its caret: the text, the character under the caret knocked out.
fn line_input<'a>(line: &Line, focused: bool, boxed: bool) -> Element<'a, Message> {
    let (before, after) = line.split();
    let mut chars = after.chars();
    let under = chars.next().map(String::from).unwrap_or_else(|| " ".into());
    let rest: String = chars.collect();
    let t = |s: String, ink: Ink| text(s).font(fonts::MONO).size(16).color(ink.color());
    let caret: Element<'a, Message> = if focused {
        fill(t(under, Ink::Base), Ink::Text).into()
    } else {
        t(under, Ink::Text).into()
    };
    let content = row![t(before.to_string(), Ink::Text), caret, t(rest, Ink::Text)];
    if !boxed {
        return content.into();
    }
    let border = if focused { Ink::Love } else { Ink::InkMuted };
    container(content)
        .padding(Padding::from([2., 8.]))
        .width(Length::Fill)
        .style(move |_| container::Style {
            background: Some(Background::Color(Ink::Base.color())),
            border: Border {
                color: border.color(),
                width: 1.,
                radius: 0.0.into(),
            },
            ..container::Style::default()
        })
        .into()
}

/// A find switch: `✓ regex` when on, dimmed when off.
fn switch<'a>(name: &str, on: bool, b: Bar) -> Element<'a, Message> {
    let (label, ink) = if on {
        (format!("✓ {name}"), Ink::Text)
    } else {
        (name.to_string(), Ink::Muted)
    };
    let body = container(rich::<Message>([seg(label, ink)]))
        .padding(Padding::from([1., 6.]))
        .style(move |_| container::Style {
            border: Border {
                color: if on {
                    Ink::Text.color()
                } else {
                    Ink::InkMuted.color()
                },
                width: 1.,
                radius: 0.0.into(),
            },
            ..container::Style::default()
        });
    mouse_area(body).on_press(Message::Bar(b)).into()
}

/// `[k] words` pairs on the status line.
fn key_hints<'a>(pairs: &[(&str, &str)]) -> Element<'a, Message> {
    let mut r = IRow::new().spacing(6).align_y(Alignment::Center);
    for (i, (k, words)) in pairs.iter().enumerate() {
        if i > 0 {
            r = r.push(rich::<Message>([seg("·", Ink::Muted)]));
        }
        r = r.push(keycap::<Message>(k.to_string()));
        r = r.push(rich::<Message>([seg(words.to_string(), Ink::Subtle)]));
    }
    r.into()
}

fn mode_block<'a>(label: &str, ink: Ink) -> Element<'a, Message> {
    let fg = match ink {
        Ink::Gold | Ink::Iris | Ink::Foam | Ink::Rose => Ink::Base,
        _ => Ink::Text,
    };
    fill(rich::<Message>([seg(format!(" {label} "), fg)]), ink)
        .padding(Padding::from([2., 0.]))
        .into()
}

fn check_words(r: &Report) -> String {
    match (r.line, r.col) {
        (Some(l), Some(c)) => format!("line {}, column {}: {}", l + 1, c + 1, r.message),
        (Some(l), None) => format!("line {}: {}", l + 1, r.message),
        _ => r.message.clone(),
    }
}

fn mode_str(mode: Option<u32>) -> String {
    mode.map(|m| format!(", mode {m:04o}")).unwrap_or_default()
}

impl App {
    pub fn view(&self) -> Element<'_, Message> {
        let t = self.tab();
        let mut col = Column::new().width(Length::Fill).height(Length::Fill);
        col = col.push(self.header()).push(rule());
        if let Some(b) = self.store_bar(t) {
            col = col.push(b).push(rule());
        }
        let focused = self.prompt.is_none() && self.help.is_none();
        let editor: Element<'_, Message> = widget::view(&t.editor, Message::Scribe)
            .focused(focused)
            .cursor_unfocused(true)
            .into();
        let body: Element<'_, Message> = match (self.help, self.pending_hints()) {
            (Some(at), _) => stack![editor, self.help_view(at)].into(),
            (None, Some(h)) => stack![editor, h].into(),
            (None, None) => editor,
        };
        col = col.push(
            container(body)
                .padding(Padding::from([4., 0.]))
                .height(Length::Fill),
        );
        col = col.push(rule());
        // The find prompt takes the bottom (ScribeFind board: the status line still says who
        // owns the file).
        let finding = matches!(self.prompt, Some(Prompt::Find(_)));
        if let (Access::RootOnly { owner, mode }, None, false) = (&t.access, &t.store, finding) {
            col = col.push(self.root_bar(owner, *mode));
        }
        if let Some(r) = &t.check {
            col = col.push(self.check_bar(r));
        }
        match &self.prompt {
            Some(Prompt::Leave { names, .. }) => col = col.push(self.leave_bar(names)),
            Some(Prompt::Changed { tab, .. }) => col = col.push(self.changed_bar(*tab)),
            Some(Prompt::Find(f)) => col = col.push(self.find_view(f)),
            _ => {}
        }
        let bottom = match &self.prompt {
            Some(p) if p.replaces_status() => self.line_view(p),
            _ => self.status(),
        };
        col = col.push(bottom);
        fill(container(col).padding(Padding::from([4., 12.])), Ink::Surface)
            .width(Length::Fill)
            .height(Length::Fill)
            .into()
    }

    fn header(&self) -> Element<'_, Message> {
        let t = self.tab();
        let path = t.shown(&self.home);
        let segs = vec![seg("@ ", Ink::Love), seg(path, Ink::Foam), seg(" »", Ink::Rose)];
        let mut tabs = IRow::new().spacing(4).align_y(Alignment::Center);
        if self.pad.on {
            tabs = tabs.push(kpad::glyph::<Message>(kpad::Glyph::Lb, kpad::Scale::default()));
        }
        if self.tabs.len() > 1 || self.pad.on {
            for (i, tab) in self.tabs.iter().enumerate() {
                let on = i == self.active;
                let mut s = vec![seg(
                    if self.pad.on {
                        format!(" {} ", tab.label())
                    } else {
                        format!(" {} {} ", i + 1, tab.label())
                    },
                    if on { Ink::Text } else { Ink::Muted },
                )];
                if tab.unsaved() && tab.path.is_some() {
                    s.push(seg("[+] ", if on { Ink::Text } else { Ink::Gold }));
                }
                let label = fill(rich::<Message>(s), if on { Ink::Pine } else { Ink::Surface })
                    .padding(Padding::from([2., 0.]));
                tabs = tabs.push(mouse_area(label).on_press(Message::TabClick(i)));
            }
        }
        if self.pad.on {
            tabs = tabs.push(kpad::glyph::<Message>(kpad::Glyph::Rb, kpad::Scale::default()));
        }
        row![
            container(rich::<Message>(segs)).width(Length::Fill).clip(true),
            tabs
        ]
        .height(HEADER)
        .align_y(Alignment::Center)
        .into()
    }

    fn pad_kind(&self) -> kpad::Kind {
        kpad::Kind::default()
    }

    fn store_bar(&self, t: &Tab) -> Option<Element<'_, Message>> {
        let store = t.store.as_ref()?;
        let what = if store.linked {
            "a link into the Nix store"
        } else {
            "in the Nix store"
        };
        let mut segs = vec![seg("read-only ", Ink::Gold), seg(format!("{what}  "), Ink::Text)];
        let mut buttons = Vec::new();
        if let Some(w) = &store.writer {
            segs.push(seg(format!("written by {} from ", w.who()), Ink::Subtle));
            segs.push(seg(w.option().to_string(), Ink::Foam));
            if !self.pad.on {
                buttons.push(button("open the CakeOS source", "g s", Ink::Gold, Bar::Source));
            }
        }
        if !self.pad.on {
            buttons.push(button("copy to a draft", "g d", Ink::HighlightMed, Bar::Draft));
        }
        Some(bar(Ink::Gold, rich::<Message>(segs), buttons))
    }

    fn root_bar(&self, owner: &str, mode: Option<u32>) -> Element<'_, Message> {
        let saving = self.saving.contains(&self.tab().id);
        let words = rich::<Message>([
            seg("you can't write this file ", Ink::Gold),
            seg(format!("{owner} owns it{}  ", mode_str(mode)), Ink::Text),
            seg(
                if saving {
                    "waiting for the password prompt"
                } else {
                    "saving asks for your password once; owner and mode stay as they are"
                },
                Ink::Subtle,
            ),
        ]);
        bar(
            Ink::Love,
            words,
            vec![
                button("save as root", ":w!", Ink::Gold, Bar::SaveRoot),
                button("save a copy", ":w ~/", Ink::HighlightMed, Bar::SaveCopy),
            ],
        )
    }

    fn check_bar(&self, r: &Report) -> Element<'_, Message> {
        let words = rich::<Message>([
            seg(format!("{} ", r.kind.name()), Ink::Love),
            seg(format!("{}  ", check_words(r)), Ink::Text),
            seg("checked as you save · saved anyway", Ink::Subtle),
        ]);
        let mut buttons = Vec::new();
        if r.line.is_some() {
            buttons.push(button("go there", "g e", Ink::HighlightMed, Bar::GotoError));
        }
        bar(Ink::Love, words, buttons)
    }

    fn leave_bar(&self, names: &[String]) -> Element<'_, Message> {
        let n = names.len();
        let what = if n == 1 {
            "1 file has changes that aren't saved: ".to_string()
        } else {
            format!("{n} files have changes that aren't saved: ")
        };
        let words = rich::<Message>([
            seg("leave ", Ink::Love),
            seg(what, Ink::Text),
            seg(names.join(", "), Ink::Iris),
        ]);
        let (save, leave) = match n {
            1 => ("save it", "leave it"),
            2 => ("save both", "leave them"),
            _ => ("save them", "leave them"),
        };
        bar(
            Ink::Love,
            words,
            vec![
                button(save, "s", Ink::Gold, Bar::LeaveSave),
                button(leave, "d", Ink::Love, Bar::LeaveDiscard),
                button("stay", "esc", Ink::HighlightMed, Bar::Stay),
            ],
        )
    }

    fn changed_bar(&self, i: usize) -> Element<'_, Message> {
        let name = self.tabs.get(i).map(|t| t.label()).unwrap_or_default();
        let words = rich::<Message>([
            seg("changed ", Ink::Love),
            seg(format!("{name} "), Ink::Iris),
            seg("changed on disk since you opened it", Ink::Text),
        ]);
        bar(
            Ink::Love,
            words,
            vec![
                button("save over it", "y", Ink::Gold, Bar::Overwrite),
                button("read it again", "r", Ink::Love, Bar::Reload),
                button("keep editing", "esc", Ink::HighlightMed, Bar::Stay),
            ],
        )
    }

    fn find_view(&self, f: &Find) -> Element<'_, Message> {
        let label = |s: &str| {
            container(rich::<Message>([seg(s.to_string(), Ink::Gold)]))
                .width(Length::Fixed(80.))
                .align_y(Alignment::Center)
        };
        let status = self.tab().editor.status();
        let count = match (&status.find, self.tab().editor.find_error()) {
            (_, Some(e)) => seg(
                format!("bad pattern: {}", e.lines().last().unwrap_or(e)),
                Ink::Love,
            ),
            (Some((at, n)), None) if !f.find.text.is_empty() => seg(
                format!("{} of {n}", at.map_or("-".to_string(), |i| i.to_string())),
                Ink::Gold,
            ),
            _ => seg("", Ink::Muted),
        };
        let find_row = row![
            label("find"),
            line_input(&f.find, f.field == Field::Find, true),
            switch("regex", f.regex, Bar::ToggleRegex),
            switch("case", f.case, Bar::ToggleCase),
            switch("word", f.word, Bar::ToggleWord),
            container(rich::<Message>([count])).width(Length::Shrink),
        ]
        .spacing(10)
        .align_y(Alignment::Center)
        .padding(Padding::from([4., 0.]));
        let mut col = column![rule(), find_row];
        if f.replacing() {
            let n = status.find.as_ref().map(|(_, n)| n.clone()).unwrap_or_default();
            let replace_row = row![
                label("replace"),
                line_input(&f.replace, f.field == Field::Replace, true),
                button("this one", "enter", Ink::Gold, Bar::ReplaceOne),
                button(&format!("all {n}"), "a", Ink::Foam, Bar::ReplaceAll),
                button("skip", "n", Ink::HighlightMed, Bar::Skip),
            ]
            .spacing(10)
            .align_y(Alignment::Center)
            .padding(Padding::from([2., 0.]));
            col = col.push(replace_row);
            let mut segs = Vec::new();
            if let Some(p) = &self.preview {
                segs.push(seg(format!("line {} would read ", p.line + 1), Ink::Subtle));
                let (a, rest) = p.text.split_at(p.replaced.start.min(p.text.len()));
                let (b, c) = rest.split_at((p.replaced.end - p.replaced.start).min(rest.len()));
                segs.push(seg(a.trim_start().to_string(), Ink::Text));
                segs.push(seg(b.to_string(), Ink::Gold));
                segs.push(seg(c.to_string(), Ink::Text));
            }
            let preview_row = row![
                container(rich::<Message>(segs)).width(Length::Fill).clip(true),
                key_hints(&[("u", "undoes a replace"), ("esc", "closes")]),
            ]
            .align_y(Alignment::Center)
            .height(STATUS);
            col = col.push(preview_row);
        }
        col.into()
    }

    /// The `:` line or the go-to-line line, in the status line's place.
    fn line_view(&self, p: &Prompt) -> Element<'_, Message> {
        let (head, line, tail): (&str, &Line, String) = match p {
            Prompt::Command { line, .. } => (":", line, "tab completes · ↑ history · esc closes".into()),
            Prompt::Goto { line } => (
                "line ",
                line,
                format!("of {} · esc closes", self.tab().editor.document().lines()),
            ),
            _ => return self.status(),
        };
        row![
            rich::<Message>([seg(head.to_string(), Ink::Gold)]),
            container(line_input(line, true, false)).width(Length::Fill),
            rich::<Message>([seg(tail, Ink::Muted)]),
        ]
        .height(STATUS)
        .align_y(Alignment::Center)
        .into()
    }

    fn status(&self) -> Element<'_, Message> {
        let t = self.tab();
        let s = t.editor.status();
        let finding = matches!(self.prompt, Some(Prompt::Find(_)));
        let block = if finding {
            mode_block("FIND", Ink::Pine)
        } else if s.read_only.is_some() {
            mode_block("RO", Ink::HighlightHigh)
        } else {
            match s.mode {
                Mode::Insert => mode_block("INS", Ink::Gold),
                Mode::Visual | Mode::VisualLine => mode_block(s.mode.short(), Ink::Iris),
                Mode::Normal => mode_block("NOR", Ink::Pine),
            }
        };
        let mut left = vec![seg(format!("{}  ", s.syntax), Ink::Text)];
        if let Some(n) = &self.notice {
            left.push(seg(n.text.clone(), if n.error { Ink::Love } else { Ink::Foam }));
        } else if let Some(store) = &t.store {
            left.push(seg(store.short(), Ink::Subtle));
        } else if t.unsaved() && s.read_only.is_none() {
            left.push(seg("[+] changed  ", Ink::Gold));
            if let Some(n) = s.changes_since_save.filter(|n| *n > 0) {
                let w = if n == 1 { "change" } else { "changes" };
                left.push(seg(format!("{n} {w} since the last save"), Ink::Subtle));
            }
            if let Access::RootOnly { owner, .. } = &t.access {
                left.push(seg(format!("  {owner} owns this file"), Ink::Subtle));
            }
        } else if let Some(r) = &s.read_only {
            left.push(seg(r.to_string(), Ink::Subtle));
        } else if let Access::RootOnly { owner, .. } = &t.access {
            left.push(seg(format!("{owner} owns this file"), Ink::Subtle));
        } else {
            left.push(seg(
                format!("{} · {} · {}", s.encoding, s.line_ending, s.indent),
                Ink::Subtle,
            ));
        }
        let hints: Element<'_, Message> = if self.pad.on {
            kpad::hints::<Message>(&pad::hints(), self.pad_kind())
        } else if !s.pending.is_empty() {
            rich::<Message>([seg(format!("{} …", s.pending), Ink::Iris)])
        } else if finding {
            rich::<Message>([seg("matches stay lit until esc", Ink::Subtle)])
        } else if s.read_only.is_some() {
            key_hints(&[("/", "find"), ("v", "select"), ("y", "copy")])
        } else if s.mode == Mode::Insert {
            key_hints(&[("esc", "normal"), ("ctrl s", "save")])
        } else if matches!(s.mode, Mode::Visual | Mode::VisualLine) {
            key_hints(&[("y", "copy"), ("d", "cut"), ("esc", "back")])
        } else {
            key_hints(&[
                ("i", "insert"),
                ("v", "select"),
                ("/", "find"),
                (":", "command"),
                ("~", "keys"),
            ])
        };
        let mut right = IRow::new().spacing(16).align_y(Alignment::Center).push(hints);
        if self.pad.on {
            let pos = format!("line {} of {}", s.line, s.lines);
            left = vec![seg(format!("{}  ", s.syntax), Ink::Text), seg(pos, Ink::Subtle)];
            if let Some((at, n)) = &s.find {
                let what = t
                    .editor
                    .find()
                    .map(|f| format!("“{}” ", f.query().pattern))
                    .unwrap_or_default();
                left.push(seg(
                    format!(" · {what}{} of {n}", at.map_or("-".into(), |i| i.to_string())),
                    Ink::Subtle,
                ));
            }
        } else {
            right = right.push(rich::<Message>([seg(format!("{}:{}", s.line, s.col), Ink::Text)]));
        }
        row![
            block,
            container(rich::<Message>(left))
                .padding(Padding::from([0., 12.]))
                .width(Length::Fill)
                .clip(true),
            right,
        ]
        .height(STATUS)
        .align_y(Alignment::Center)
        .into()
    }

    /// The which-key box while a chord is pending (`g` …).
    fn pending_hints(&self) -> Option<Element<'_, Message>> {
        let e = &self.tab().editor;
        if e.pending().is_empty() {
            return None;
        }
        let hints = e.hints();
        if hints.is_empty() {
            return None;
        }
        let mut c = Column::new().spacing(2);
        for (k, desc, active) in hints.into_iter().take(16) {
            let ink = if active { Ink::Text } else { Ink::Muted };
            c = c.push(rich::<Message>([
                seg(format!("{k:>6}  "), Ink::Gold),
                seg(desc, ink),
            ]));
        }
        let boxed = fill(c, Ink::Overlay).padding(10).style(|_| container::Style {
            background: Some(Background::Color(Ink::Overlay.color())),
            border: Border {
                color: Ink::InkMuted.color(),
                width: 1.,
                radius: 0.0.into(),
            },
            ..container::Style::default()
        });
        Some(
            container(boxed)
                .width(Length::Fill)
                .height(Length::Fill)
                .align_x(Alignment::End)
                .align_y(Alignment::End)
                .padding(8)
                .into(),
        )
    }

    /// `~`: every key of the mode, scrolled from `at`.
    fn help_view(&self, at: usize) -> Element<'_, Message> {
        let e = &self.tab().editor;
        let entries = e.keymap().help(e.section());
        let rows = ((self.size.height - 200.) / 20.).max(8.) as usize;
        let mut c = Column::new().spacing(2);
        c = c.push(rich::<Message>([
            seg("keys ", Ink::Gold),
            seg(
                format!("{} mode · j k scroll · esc closes", e.mode().short()),
                Ink::Muted,
            ),
        ]));
        for h in entries.iter().skip(at).take(rows) {
            let (ink, extra) = match &h.state {
                hecate_keys::HelpState::Active => (Ink::Text, String::new()),
                hecate_keys::HelpState::Inactive(why) => (Ink::Muted, format!("  ({why})")),
            };
            c = c.push(rich::<Message>([
                seg(format!("{:>12}  ", h.keys), Ink::Gold),
                seg(h.desc.clone(), ink),
                seg(extra, Ink::Muted),
            ]));
        }
        let boxed = container(c)
            .padding(12)
            .width(Length::Fixed(640.))
            .style(|_| container::Style {
                background: Some(Background::Color(Ink::Overlay.color())),
                border: Border {
                    color: Ink::Pine.color(),
                    width: 1.,
                    radius: 0.0.into(),
                },
                ..container::Style::default()
            });
        container(boxed)
            .width(Length::Fill)
            .height(Length::Fill)
            .align_x(Alignment::Center)
            .align_y(Alignment::Center)
            .into()
    }
}
