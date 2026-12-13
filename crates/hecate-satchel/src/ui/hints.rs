//! Which-key hints and the help list.
//!
//! After the first key of a chord (`g`, `,`, `m`, `c`) the hints panel lists what can follow,
//! as the SatchelGoto board draws it: the key in gold, what it does beside it, in columns.
//! `~` or F1 opens the help: every chord of the section the keys go to, the ones the keymap
//! names but Satchel can't run listed after them with the reason.

use haiiro_iced::iced::widget::{Column, Row, column, container};
use haiiro_iced::iced::{Background, Element, Length, Padding};
use haiiro_iced::tokens::Ink;
use haiiro_iced::{rich, seg};

use hecate_keys::{HelpEntry, HelpState};

use super::Message;
use super::fmt;

/// One hint: the key that comes next and what the chord does.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Hint {
    pub key: String,
    pub desc: String,
}

/// The help list's state.
#[derive(Clone, Debug)]
pub struct Help {
    pub section: String,
    pub entries: Vec<HelpEntry>,
    pub cursor: usize,
    pub filter: Option<String>,
}

impl Help {
    pub fn shown(&self) -> Vec<&HelpEntry> {
        let f = self.filter.as_deref().unwrap_or("").to_lowercase();
        self.entries
            .iter()
            .filter(|e| {
                f.is_empty()
                    || e.desc.to_lowercase().contains(&f)
                    || e.keys.to_lowercase().contains(&f)
                    || e.run.to_lowercase().contains(&f)
            })
            .collect()
    }
}

fn panel<'a>(content: impl Into<Element<'a, Message>>) -> Element<'a, Message> {
    container(content)
        .width(Length::Fill)
        .padding(Padding::from([6., 12.]))
        .style(|_| container::Style {
            background: Some(Background::Color(Ink::Surface.color())),
            border: haiiro_iced::iced::Border {
                color: Ink::Pine.color(),
                width: 1.,
                radius: 0.into(),
            },
            ..container::Style::default()
        })
        .into()
}

/// The hints panel for `pending` (the keys pressed so far), `width` pixels wide.
pub fn which_key<'a>(pending: &str, hints: &[Hint], width: f32) -> Element<'a, Message> {
    let key_w = hints.iter().map(|h| fmt::cells(&h.key)).max().unwrap_or(1);
    let desc_w = hints
        .iter()
        .map(|h| fmt::cells(&h.desc))
        .max()
        .unwrap_or(10)
        .min(36);
    let cell = (key_w + desc_w + 4) as f32 * 8.;
    let per_row = ((width - 24.) / cell).floor().max(1.) as usize;
    let mut col = Column::new().push(rich::<Message>([
        seg(format!("{pending} "), Ink::Gold),
        seg("…", Ink::Muted),
    ]));
    for chunk in hints.chunks(per_row) {
        let mut r = Row::new();
        for h in chunk {
            r = r.push(
                container(rich::<Message>([
                    seg(format!("{:>w$}  ", h.key, w = key_w), Ink::Gold),
                    seg(fmt::fit(&h.desc, desc_w), Ink::Text),
                ]))
                .width(cell),
            );
        }
        col = col.push(r);
    }
    panel(col)
}

/// The help list, `rows` lines tall.
pub fn help<'a>(h: &Help, rows: usize) -> Element<'a, Message> {
    let shown = h.shown();
    let key_w = shown
        .iter()
        .map(|e| fmt::cells(&e.keys))
        .max()
        .unwrap_or(4)
        .min(16);
    let mut col = column![rich::<Message>([
        seg("help ", Ink::Gold),
        seg(format!("[{}]", h.section), Ink::Foam),
        seg(
            match &h.filter {
                Some(f) => format!("  filter: {f}"),
                None => "  / to filter, Esc to close".into(),
            },
            Ink::Muted
        ),
    ])];
    let rows = rows.saturating_sub(2).max(1);
    let start = h.cursor.saturating_sub(rows.saturating_sub(1));
    for (i, e) in shown.iter().enumerate().skip(start).take(rows) {
        let on = i == h.cursor;
        let (desc_ink, why) = match &e.state {
            HelpState::Active => (Ink::Text, String::new()),
            HelpState::Inactive(r) => (Ink::Muted, format!("  ({r})")),
        };
        let line = rich::<Message>([
            seg(if on { "» " } else { "  " }, Ink::Rose),
            seg(
                format!("{:<w$}  ", fmt::fit(&e.keys, key_w), w = key_w),
                Ink::Gold,
            ),
            seg(format!("{:<44}  ", fmt::fit(&e.desc, 44)), desc_ink),
            seg(format!("{}{why}", e.run), Ink::Muted),
        ]);
        col = col.push(
            container(line)
                .width(Length::Fill)
                .style(move |_| container::Style {
                    background: on.then(|| Background::Color(Ink::HighlightLow.color())),
                    ..container::Style::default()
                }),
        );
    }
    if shown.is_empty() {
        col = col.push(rich::<Message>([seg("  nothing matches", Ink::Muted)]));
    }
    panel(col)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_help_filter_looks_at_keys_words_and_commands() {
        let e = |k: &str, d: &str, r: &str| HelpEntry {
            keys: k.into(),
            desc: d.into(),
            run: r.into(),
            state: HelpState::Active,
        };
        let h = Help {
            section: "mgr".into(),
            entries: vec![
                e("g h", "Go home", "cd ~"),
                e("y", "Yank", "yank"),
                e("x", "Cut", "yank --cut"),
            ],
            cursor: 0,
            filter: Some("YANK".into()),
        };
        let keys: Vec<_> = h.shown().iter().map(|e| e.keys.clone()).collect();
        assert_eq!(keys, ["y", "x"]);
    }
}
