//! The layouts. Scry never paints behind the stage: mpv's picture is a subsurface under the
//! window, so every region around the stage fills itself with base and the stage stays clear.

use std::path::Path;
use std::time::Instant;

use haiiro_iced::iced::widget::{Column, Row, container, space, stack};
use haiiro_iced::iced::{Alignment, Background, Border, Element, Length, Padding};
use haiiro_iced::{Ink, Role, keycap, rich, scroll, seg, segmented, text};
use hecate_scry::{FontBackground, Kind, info};

use super::update::background_index;
use super::{App, Message, Prompt, PromptFor, Screen, files};
use crate::gallery::{self, view as gview};
use crate::media::view::{self as mview, Bar, Entry, PaneKeys};

/// The header's and the status line's height.
pub const HEADER: f32 = 30.;
pub const STATUS: f32 = 26.;
/// The info pane's width.
pub const INFO_W: f32 = 320.;

fn fill<'a>(content: impl Into<Element<'a, Message>>, ink: Ink) -> container::Container<'a, Message> {
    container(content).style(move |_| container::Style {
        background: Some(Background::Color(ink.color())),
        ..container::Style::default()
    })
}

fn hline<'a>() -> Element<'a, Message> {
    fill(space::horizontal(), Ink::InkHairline)
        .width(Length::Fill)
        .height(1)
        .into()
}

/// A keymap key as a key cap shows it: `<Space>` is "space", `<S-Left>` "S-left".
pub fn cap_text(keys: &str) -> String {
    keys.split(' ')
        .map(|k| match k.strip_prefix('<').and_then(|k| k.strip_suffix('>')) {
            Some(inner) => inner.to_lowercase(),
            None => k.to_string(),
        })
        .collect::<Vec<_>>()
        .join(" ")
}

impl App {
    /// The keys for these commands in `section`, joined ("h l"); `None` when none is bound.
    pub fn keys_for(&self, section: &str, runs: &[&str]) -> Option<String> {
        let mut out = Vec::new();
        for run in runs {
            let want = hecate_keys::Action::parse(run).ok()?;
            if let Some(c) = self
                .keymap
                .chords(section)
                .iter()
                .find(|c| c.run.first() == Some(&want))
            {
                out.push(cap_text(&c.keys_text()));
            }
        }
        (!out.is_empty()).then(|| out.join(" "))
    }

    /// The status line's hints for what is on screen (the boards' lists).
    fn hints(&self) -> Vec<(String, &'static str)> {
        let section = self.section();
        let list: &[(&[&str], &'static str)] = match section {
            "gallery" => &[
                (&["arrow -1", "arrow down", "arrow up", "arrow 1"], "move"),
                (&["toggle"], "select"),
                (&["filter"], "filter"),
                (&["remove"], "trash"),
                (&["rename"], "rename"),
                (&["copy path"], "copy path"),
                (&["slideshow"], "slideshow"),
                (&["open"], "open"),
            ],
            "media" if self.is_audio() => &[
                (&["pause"], "pause"),
                (&["seek -5", "seek 5"], "5 s"),
                (&["arrow 1", "arrow -1"], "track"),
                (&["shuffle"], "shuffle"),
                (&["repeat"], "repeat"),
                (&["mute"], "mute"),
            ],
            "media" => &[
                (&["pause"], "pause"),
                (&["seek -5", "seek 5"], "5 s"),
                (&["chapter -1", "chapter 1"], "chapter"),
                (&["speed down", "speed up"], "speed"),
                (&["ab_loop a", "ab_loop b"], "loop"),
                (&["mute"], "mute"),
                (&["fullscreen"], "fullscreen"),
            ],
            "font" => &[
                (&["arrow -1", "arrow 1"], "previous, next"),
                (&["zoom 1", "zoom -1"], "size"),
                (&["sample"], "your own line"),
                (&["glyphs"], "glyphs"),
                (&["background"], "background"),
                (&["info"], "info"),
            ],
            _ => &[
                (&["arrow -1", "arrow 1"], "previous, next"),
                (&["zoom 1", "zoom -1"], "zoom"),
                (&["actual"], "1:1"),
                (&["rotate 1"], "rotate"),
                (&["dither"], "dither"),
                (&["fullscreen"], "fullscreen"),
                (&["gallery"], "gallery"),
            ],
        };
        list.iter()
            .filter_map(|(runs, word)| Some((self.keys_for(section, runs)?, *word)))
            .collect()
    }

    pub fn view(&self) -> Element<'_, Message> {
        let root: Element<'_, Message> = if self.pad_mode && self.screen == Screen::Single {
            self.pad_view()
        } else if self.fullscreen && self.screen == Screen::Single {
            self.stage()
        } else {
            let body = match self.screen {
                Screen::Grid => fill(
                    gview::grid(&self.gallery, &self.thumbs, &self.media.durations, &self.layout),
                    Ink::Base,
                )
                .width(Length::Fill)
                .height(Length::Fill)
                .into(),
                Screen::Single if self.is_audio() => self.audio_view(),
                Screen::Single if self.is_media() => self.video_view(),
                Screen::Single => self.single_view(),
            };
            let bottom: Element<'_, Message> = match &self.prompt {
                Some(p) => prompt_view(p),
                None => self.status_view(),
            };
            Column::new()
                .push(self.header_view())
                .push(hline())
                .push(body)
                .push(bottom)
                .into()
        };
        let root = match &self.help {
            Some(_) => stack![root, self.help_view()].into(),
            None => root,
        };
        hecate_scry::host(&[&self.scry], root)
    }

    fn stage(&self) -> Element<'_, Message> {
        container(self.scry.view().map(Message::Scry))
            .width(Length::Fill)
            .height(Length::Fill)
            .into()
    }

    fn header_view(&self) -> Element<'_, Message> {
        let mut segs = vec![seg("@ ", Ink::Love)];
        let shown = match self.screen {
            Screen::Single => self.scry.path().map(Path::to_path_buf),
            Screen::Grid => self.gallery.dir.clone(),
        };
        if let Some(p) = &shown {
            let full = info::home_relative(p);
            match (self.screen, full.rsplit_once('/')) {
                (Screen::Single, Some((dir, name))) => {
                    segs.push(seg(format!("{dir}/"), Ink::Foam));
                    segs.push(seg(name.to_string(), Ink::Text));
                }
                _ => segs.push(seg(full, Ink::Foam)),
            }
        } else if self.screen == Screen::Grid {
            segs.push(seg("these files", Ink::Foam));
        }
        segs.push(seg(" »", Ink::Rose));
        if let Some(f) = &self.gallery.filter
            && self.screen == Screen::Grid
        {
            segs.push(seg(format!("   filter {f}"), Ink::Gold));
        }
        if self.slideshow.is_some() {
            segs.push(seg("   slideshow", Ink::Gold));
        }
        if self.listing {
            segs.push(seg("   reading the folder…", Ink::Muted));
        }
        let mut right = Row::new().spacing(12).align_y(Alignment::Center);
        match self.screen {
            Screen::Single if self.is_font() => {
                let on = FontBackground::ALL
                    .iter()
                    .position(|b| *b == self.scry.font_background())
                    .unwrap_or(1);
                right = right
                    .push(text(Role::Body, "background").ink(Ink::Subtle))
                    .push(segmented(
                        ["black", "haiiro", "paper"],
                        on,
                        Message::FontBackground,
                    ));
            }
            Screen::Single if !self.is_media() => {
                right = right
                    .push(text(Role::Body, "background").ink(Ink::Subtle))
                    .push(segmented(
                        ["black", "checker", "haiiro"],
                        background_index(self.background),
                        Message::Background,
                    ));
            }
            Screen::Grid => {
                right = right
                    .push(text(Role::Body, "size").ink(Ink::Subtle))
                    .push(segmented(
                        gallery::SIZES.map(|s| s.0),
                        self.gallery.size,
                        Message::Size,
                    ))
                    .push(space::horizontal().width(8))
                    .push(text(Role::Body, "show").ink(Ink::Subtle))
                    .push(segmented(gallery::SHOW, self.gallery.show, Message::Show));
            }
            _ => {}
        }
        fill(
            Row::new()
                .push(container(rich::<Message>(segs)).width(Length::Fill).clip(true))
                .push(right)
                .align_y(Alignment::Center)
                .padding(Padding::from([0., 16.])),
            Ink::Base,
        )
        .width(Length::Fill)
        .height(HEADER)
        .align_y(Alignment::Center)
        .into()
    }

    /// The info pane: what the widget knows, then the person's own tags and rating.
    fn info_pane(&self) -> Element<'_, Message> {
        let i = self.scry.info();
        let mut col = Column::new().push(info::view(&i));
        let yours = files::yours(&i.path);
        if !yours.is_empty() {
            let mut y = Column::new()
                .push(haiiro_iced::hr())
                .push(text(Role::Label, "yours").ink(Ink::InkMuted))
                .spacing(6);
            for (label, value) in yours {
                y = y.push(
                    Row::new()
                        .push(container(text(Role::Body, label).ink(Ink::Muted)).width(120))
                        .push(text(Role::Body, value).ink(Ink::Gold))
                        .spacing(8),
                );
            }
            col = col.push(container(y).padding(Padding::from([0., 16.])));
        }
        if self.is_font()
            && let Some(keys) = self.keys_for("font", &["info"])
        {
            col = col.push(
                Row::new()
                    .push(keycap(keys))
                    .push(text(Role::Caption, "hides this.").ink(Ink::Subtle))
                    .spacing(6)
                    .align_y(Alignment::Center)
                    .padding(Padding::from([8., 16.])),
            );
        }
        fill(scroll(col).height(Length::Fill), Ink::Base)
            .width(INFO_W)
            .height(Length::Fill)
            .into()
    }

    fn strip(&self) -> Option<Element<'_, Message>> {
        (self.gallery.len() > 1).then(|| {
            Column::new()
                .push(hline())
                .push(fill(
                    gview::strip(&self.gallery, &self.thumbs, self.sorted),
                    Ink::Base,
                ))
                .into()
        })
    }

    /// The line under a font: what its keys do, and whose letters these are.
    fn font_note(&self) -> Element<'_, Message> {
        let words = |w: &'static str| text(Role::Caption, w).ink(Ink::InkMuted);
        let mut line = Row::new().spacing(6).align_y(Alignment::Center);
        if let Some(k) = self.keys_for("font", &["sample"]) {
            line = line.push(keycap(k)).push(words("types your own line ·"));
        }
        if let Some(k) = self.keys_for("font", &["glyphs"]) {
            line = line.push(keycap(k)).push(words(if self.scry.all_glyphs() {
                "back to the samples ·"
            } else {
                "every glyph in the file ·"
            }));
        }
        if self.scry.all_glyphs()
            && let Some(k) = self.keys_for("font", &["arrow down", "arrow up"])
        {
            line = line.push(keycap(k)).push(words("pages ·"));
        }
        line = line.push(words(
            "the letters above are drawn by the file itself, never by an installed copy",
        ));
        fill(line.padding(Padding::from([6., 20.])), Ink::Base)
            .width(Length::Fill)
            .clip(true)
            .into()
    }

    fn single_view(&self) -> Element<'_, Message> {
        let stage = if self.is_font() && self.scry.font_face().is_some() {
            Column::new()
                .push(self.stage())
                .push(self.font_note())
                .width(Length::Fill)
                .into()
        } else {
            self.stage()
        };
        let mut top = Row::new().push(stage);
        if self.info {
            top = top.push(mview::rule()).push(self.info_pane());
        }
        let mut col = Column::new().push(container(top).height(Length::Fill));
        if let Some(s) = self.strip() {
            col = col.push(s);
        }
        col.height(Length::Fill).into()
    }

    /// The seek bar and the transport line, on base.
    fn transport(&self) -> Element<'_, Message> {
        let p = self.scry.playback();
        let what = if self.is_audio() {
            self.scry
                .info()
                .audio
                .as_ref()
                .and_then(|a| a.title.clone())
                .or_else(|| self.media.title.clone())
        } else {
            p.position
                .and_then(|t| self.media.chapter_at(t))
                .map(|c| c.title.clone())
        };
        fill(
            Column::new()
                .push(mview::seek_bar(Bar::of(p, &self.media)))
                .push(mview::transport(p, &self.media, what))
                .spacing(4)
                .padding(Padding::from([6., 16.])),
            Ink::Base,
        )
        .width(Length::Fill)
        .into()
    }

    fn video_view(&self) -> Element<'_, Message> {
        let mut stage = stack![self.stage()];
        if let (Some(d), Some(path)) = (self.scry.playback().duration, self.scry.path())
            && let Some(pv) = mview::hover_preview(&self.media, d, path)
        {
            stage = stage.push(pv);
        }
        let mut top = Row::new().push(stage.width(Length::Fill).height(Length::Fill));
        if self.info {
            let info = self.scry.info();
            let picture = info
                .sections()
                .into_iter()
                .find(|s| s.title == "picture")
                .map(|s| s.rows)
                .unwrap_or_default();
            let keys = PaneKeys {
                chapter: self.keys_for("media", &["chapter -1", "chapter 1"]),
                audio: self.keys_for("media", &["track audio"]),
                sub: self.keys_for("media", &["track sub"]),
                screenshot: self.keys_for("media", &["screenshot"]),
            };
            let shots = info::home_relative(&self.cfg.screenshots);
            top = top.push(mview::rule()).push(
                fill(mview::side_pane(&self.media, picture, &keys, shots), Ink::Base).height(Length::Fill),
            );
        }
        Column::new()
            .push(container(top).height(Length::Fill))
            .push(self.transport())
            .into()
    }

    fn audio_view(&self) -> Element<'_, Message> {
        let playing = self.scry.path();
        let mut n = 0;
        let entries: Vec<Entry> = self
            .gallery
            .items()
            .iter()
            .filter(|i| i.kind == gallery::Kind::Audio)
            .filter_map(|it| {
                n += 1;
                let index = self.gallery.position_of(&it.path)?;
                let tags = self.media.tags.get(&it.path);
                Some(Entry {
                    number: tags.and_then(|t| t.track).map_or(n, |t| t as usize),
                    title: tags.and_then(|t| t.title.clone()).unwrap_or_else(|| it.name()),
                    duration: self
                        .media
                        .durations
                        .get(&it.path)
                        .copied()
                        .or_else(|| tags.and_then(|t| t.duration)),
                    on: playing == Some(it.path.as_path()),
                    index,
                })
            })
            .collect();
        let mut top = Row::new().push(self.stage());
        if self.info && entries.len() > 1 {
            top = top
                .push(mview::rule())
                .push(fill(mview::playlist(entries, &self.media), Ink::Base).height(Length::Fill));
        }
        Column::new()
            .push(container(top).height(Length::Fill))
            .push(self.transport())
            .into()
    }

    /// What the status line says about the file: name, size, and how it is shown or when it
    /// was made.
    fn file_words(&self) -> Vec<haiiro_iced::text::Seg> {
        let mut out = Vec::new();
        match self.screen {
            Screen::Grid => {
                if let Some(it) = self.gallery.current() {
                    out.push(seg(it.name(), Ink::Text));
                    out.push(seg(format!("   {}", info::size(it.bytes)), Ink::Subtle));
                    if let Some(t) = it.modified {
                        out.push(seg(format!(" · {}", info::local_time(t)), Ink::Subtle));
                    }
                }
                let marked = self.gallery.marks.len();
                if marked > 0 {
                    out.push(seg(format!("   {marked} selected"), Ink::Gold));
                }
            }
            Screen::Single => {
                let i = self.scry.info();
                if i.path.as_os_str().is_empty() {
                    return out;
                }
                if let Some(face) = self.scry.font_face() {
                    out.push(seg(face.family.clone(), Ink::Text));
                    out.push(seg(
                        format!("   {} · {} glyphs", face.style, face.glyphs),
                        Ink::Subtle,
                    ));
                    return out;
                }
                out.push(seg(i.name(), Ink::Text));
                if let Some(b) = i.bytes {
                    out.push(seg(format!("   {}", info::size(b)), Ink::Subtle));
                }
                if !self.is_media()
                    && let Some(s) = &i.shown
                {
                    let words = match i.pixels {
                        Some((w, h)) => {
                            let (how, pct) = s.split_once(" · ").unwrap_or((s.as_str(), ""));
                            if pct.is_empty() {
                                format!("{how} {w}×{h}")
                            } else {
                                format!("{how} {w}×{h} · {pct}")
                            }
                        }
                        None => s.clone(),
                    };
                    out.push(seg(format!("   {words}"), Ink::Subtle));
                }
            }
        }
        out
    }

    fn status_view(&self) -> Element<'_, Message> {
        let mode = match self.screen {
            Screen::Grid => "GRID",
            Screen::Single if self.is_media() => "PLAY",
            Screen::Single => "VIEW",
        };
        let chip = fill(text(Role::Body, mode).ink(Ink::Base), Ink::Pine)
            .padding(Padding::from([2., 8.]))
            .align_y(Alignment::Center);
        let mut right = Row::new().spacing(6).align_y(Alignment::Center);
        if let Some(n) = &self.notice {
            right =
                right.push(text(Role::Body, n.text.clone()).ink(if n.error { Ink::Love } else { Ink::Foam }));
        } else {
            for (i, (keys, word)) in self.hints().into_iter().enumerate() {
                if i > 0 {
                    right = right.push(text(Role::Body, "·").ink(Ink::Muted));
                }
                right = right
                    .push(keycap(keys))
                    .push(text(Role::Body, word).ink(Ink::Subtle));
            }
        }
        if !self.pending.is_empty() {
            let p: Vec<String> = self.pending.iter().map(|k| cap_text(&k.to_string())).collect();
            right = right.push(text(Role::Body, format!("  {} …", p.join(" "))).ink(Ink::Gold));
        }
        let audio = self.audio_list();
        let pos = if self.gallery.is_empty() {
            "0/0".to_string()
        } else if self.screen == Screen::Single
            && self.is_audio()
            && let Some(i) = self.scry.path().and_then(|p| audio.iter().position(|a| a == p))
        {
            // Audio counts the playlist, as the board does.
            format!("{}/{}", i + 1, audio.len())
        } else {
            format!("{}/{}", self.gallery.cursor() + 1, self.gallery.len())
        };
        right = right.push(text(Role::Body, format!("  {pos}")).ink(Ink::Text));
        fill(
            Row::new()
                .push(chip)
                .push(container(rich::<Message>(self.file_words())).padding(Padding::from([0., 12.])))
                .push(container(right).align_right(Length::Fill).clip(true))
                .align_y(Alignment::Center)
                .padding(Padding::from([0., 16.])),
            Ink::Base,
        )
        .width(Length::Fill)
        .height(STATUS)
        .align_y(Alignment::Center)
        .into()
    }

    /// The ScryPad board: the picture is the screen, the hint strip along the bottom comes and
    /// goes with pad input.
    fn pad_view(&self) -> Element<'_, Message> {
        let now = Instant::now();
        if !self.pad.hints_shown(now) {
            return self.stage();
        }
        let ctx = self.pad_context();
        let playing = self.scry.is_playing() && self.kind().is_some_and(|k| k != Kind::Still);
        let a_word = match ctx {
            super::pad::Context::Media => {
                if self.scry.playback().paused {
                    "play"
                } else {
                    "pause"
                }
            }
            _ if playing => "pause",
            _ => "play",
        };
        let actions = super::pad::actions(ctx, a_word);
        let i = self.scry.info();
        let fit = i.shown.clone().unwrap_or_default();
        let mode = if self.is_media() { "PLAY" } else { "VIEW" };
        let strip = fill(
            Row::new()
                .push(fill(text(Role::Body, mode).ink(Ink::Base), Ink::Pine).padding(Padding::from([2., 8.])))
                .push(text(Role::Body, i.name()).ink(Ink::Text))
                .push(
                    text(
                        Role::Body,
                        format!(
                            "{} of {}{}",
                            self.gallery.cursor() + 1,
                            self.gallery.len(),
                            if fit.is_empty() {
                                String::new()
                            } else {
                                format!(" · {fit}")
                            }
                        ),
                    )
                    .ink(Ink::Subtle),
                )
                .push(space::horizontal())
                .push(haiiro_iced::pad::hints::<Message>(&actions, self.pad.pad.kind()))
                .spacing(16)
                .align_y(Alignment::Center)
                .padding(Padding::from([10., 24.])),
            Ink::Base,
        )
        .width(Length::Fill);
        Column::new().push(self.stage()).push(strip).into()
    }

    fn help_view(&self) -> Element<'_, Message> {
        let Some(h) = &self.help else {
            return space::horizontal().into();
        };
        let mut col = Column::new()
            .push(
                Row::new()
                    .push(text(Role::Label, format!("keys · {}", h.section)).ink(Ink::InkMuted))
                    .push(space::horizontal())
                    .push(text(Role::Caption, "j k scroll · any other key closes").ink(Ink::Subtle)),
            )
            .spacing(4);
        for e in h.entries.iter().skip(h.top).take(28) {
            let (ink, note) = match &e.state {
                hecate_keys::HelpState::Active => (Ink::Text, String::new()),
                hecate_keys::HelpState::Inactive(why) => (Ink::Muted, format!("  ({why})")),
            };
            col = col.push(
                Row::new()
                    .push(container(text(Role::Body, cap_text(&e.keys)).ink(Ink::Gold)).width(140))
                    .push(text(Role::Body, format!("{}{note}", e.desc)).ink(ink).truncate())
                    .spacing(8),
            );
        }
        for d in self.keymap.diagnostics().iter().take(4) {
            col = col.push(text(Role::Caption, d.to_string()).ink(Ink::Love).truncate());
        }
        container(
            container(col)
                .padding(Padding::from([12., 16.]))
                .width(720)
                .style(|_| container::Style {
                    background: Some(Background::Color(Ink::Surface.color())),
                    border: Border {
                        color: Ink::Pine.color(),
                        width: 1.,
                        radius: 0.into(),
                    },
                    ..container::Style::default()
                }),
        )
        .center(Length::Fill)
        .into()
    }
}

fn prompt_view(p: &Prompt) -> Element<'_, Message> {
    let word = match p.purpose {
        PromptFor::Sample { .. } => "your own line: ",
        PromptFor::Filter { .. } => "filter: ",
        PromptFor::Rename(_) => "rename to: ",
    };
    let before: String = p.text.chars().take(p.cursor).collect();
    let after: String = p.text.chars().skip(p.cursor).collect();
    let line = rich::<Message>([
        seg(word, Ink::Gold),
        seg(before, Ink::Text),
        seg("▏", Ink::Rose),
        seg(after, Ink::Text),
    ]);
    fill(
        Row::new()
            .push(line)
            .push(space::horizontal())
            .push(text(Role::Caption, "enter keeps it · esc cancels").ink(Ink::Subtle))
            .align_y(Alignment::Center)
            .padding(Padding::from([0., 16.])),
        Ink::Surface,
    )
    .width(Length::Fill)
    .height(STATUS)
    .align_y(Alignment::Center)
    .into()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn key_caps_read_like_the_boards() {
        assert_eq!(cap_text("<Space>"), "space");
        assert_eq!(cap_text("h"), "h");
        assert_eq!(cap_text("g g"), "g g");
        assert_eq!(cap_text("<Enter>"), "enter");
    }
}
