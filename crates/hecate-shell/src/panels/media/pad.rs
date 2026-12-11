//! The media panel's pad layout: the art and the track, the seek bar (LT/RT seek 5 s while it
//! is focused), then 64px rows for play or pause, previous, next, shuffle and repeat. LB/RB
//! switch players when more than one is open; B closes.

use haiiro_iced::iced;
use haiiro_iced::pad::{self, Actions, Glyph, Icon, Look, Scale};
use haiiro_iced::tokens::Ink;
use haiiro_iced::{Pixelate, Slider};
use iced::widget::{Column, Space, column, container, image, row, stack};
use iced::{Alignment, Element, Length, Padding};

use super::{Media, Message, clock};
use crate::core::panel::Ctx;
use crate::panels::common;
use crate::panels::pad as pp;
use crate::services::mpris::{Loop, Player};

pub const WIDTH: f32 = 820.;
const ART: f32 = 240.;
/// The visualiser's bars beside the art, under the track.
pub const BARS: usize = 60;

pub const PLAY: &str = "media-play";
pub const PREVIOUS: &str = "media-previous";
pub const NEXT: &str = "media-next";
pub const SEEK: &str = "media-seek";
pub const SHUFFLE: &str = "media-shuffle";
pub const REPEAT: &str = "media-repeat";

/// Repeat's next state, as the desktop toggle cycles it.
pub fn next_loop(l: Loop) -> Loop {
    match l {
        Loop::None => Loop::Playlist,
        Loop::Playlist => Loop::Track,
        Loop::Track => Loop::None,
    }
}

pub fn actions(m: &Media) -> Actions {
    let mut a = Actions::new().a("select").b("close");
    if m.active().is_some() {
        a = a.triggers("seek");
    }
    if m.state.players.len() > 1 {
        a = a.tabs("player");
    }
    a
}

fn control<'a>(
    m: &'a Media,
    id: &'static str,
    icon: Option<Icon>,
    label: impl Into<String>,
    enabled: bool,
    right: Option<Element<'a, Message>>,
    on_a: Message,
) -> Element<'a, Message> {
    let ink = if enabled { Ink::Text } else { Ink::Muted };
    let mut it = m
        .pad
        .item(id, pp::row_content(icon, label, ink, None, right))
        .look(Look::Row);
    if enabled {
        it = it.on_a(on_a);
    }
    it.into()
}

fn playing<'a>(m: &'a Media, p: &'a Player, ctx: &Ctx) -> Element<'a, Message> {
    let length_s = p.track.length / 1_000_000;
    let position_s = p.position_at(m.now_ms) / 1_000_000;
    let shown = m.seeking.unwrap_or(position_s as f32);
    let can_seek = p.can_seek && length_s > 0;
    let art: Element<'a, Message> = match &m.art {
        Some((_, h)) => image(h.clone())
            .width(ART)
            .height(ART)
            .filter_method(image::FilterMethod::Nearest)
            .into(),
        None => haiiro_iced::dith(haiiro_iced::dither::Dith::Muted)
            .size(ART, ART)
            .into(),
    };
    let or = |s: &str, d: &str| if s.is_empty() { d.to_owned() } else { s.to_owned() };
    let mut info = Column::new()
        .spacing(10.)
        .width(Length::Fill)
        .push(haiiro_iced::body(p.short_name.clone()).ink(Ink::Subtle))
        .push(
            haiiro_iced::body(or(&p.track.title, "unknown title"))
                .size(32.)
                .truncate()
                .width(Length::Fill),
        )
        .push(
            haiiro_iced::body(or(&p.track.artist, "unknown artist"))
                .size(pp::MD)
                .ink(Ink::Foam)
                .truncate()
                .width(Length::Fill),
        );
    if !p.track.album.is_empty() {
        info = info.push(
            haiiro_iced::body(p.track.album.clone())
                .ink(Ink::Muted)
                .truncate()
                .width(Length::Fill),
        );
    }
    let info = info
        .height(ART)
        .push(Space::new().height(Length::Fill))
        .push(haiiro_iced::pixel::spark(m.bars(ctx, BARS), true));
    let muted = Ink::Subtle.color();
    let time = |s: i64| if length_s > 0 { clock(s) } else { "-:--".into() };
    let seek = m
        .pad
        .item(
            SEEK,
            container(
                column![
                    row![
                        haiiro_iced::body(time(shown as i64)).ink(Ink::Subtle),
                        Space::new().width(Length::Fill),
                        haiiro_iced::body(time(length_s)).ink(Ink::Subtle),
                    ],
                    row![
                        pad::glyph_ink(Glyph::Lt, Scale::X1, muted),
                        Slider::new(0.0..=(length_s.max(1) as f32), shown, Message::Seek)
                            .step(1.)
                            .disabled(!can_seek)
                            .on_release(Message::SeekEnd),
                        pad::glyph_ink(Glyph::Rt, Scale::X1, muted),
                    ]
                    .spacing(16.)
                    .align_y(Alignment::Center),
                ]
                .spacing(8.),
            )
            .padding(Padding::from([10., 20.])),
        )
        .look(Look::Row);
    let seek: Element<'a, Message> = if can_seek {
        seek.on_step(Message::PadSeek(-5), Message::PadSeek(5)).into()
    } else {
        seek.into()
    };
    let shuffle = p.shuffle.unwrap_or(false);
    let looping = p.loop_status.unwrap_or(Loop::None);
    column![
        row![art, info].spacing(24.),
        seek,
        control(
            m,
            PLAY,
            Some(Icon::Media),
            if p.is_playing() { "pause" } else { "play" },
            p.can_toggle(),
            None,
            Message::PlayPause,
        ),
        control(
            m,
            PREVIOUS,
            None,
            "‹‹ previous",
            p.can_go_previous,
            None,
            Message::Previous
        ),
        control(m, NEXT, None, "next ››", p.can_go_next, None, Message::Next),
        control(
            m,
            SHUFFLE,
            None,
            "shuffle",
            p.shuffle.is_some() && p.can_control,
            Some(pp::state_box(shuffle, if shuffle { "on" } else { "off" })),
            Message::Shuffle(!shuffle),
        ),
        control(
            m,
            REPEAT,
            None,
            "repeat",
            p.loop_status.is_some() && p.can_control,
            Some(pp::state_box(
                looping != Loop::None,
                match looping {
                    Loop::None => "off",
                    Loop::Playlist => "all",
                    Loop::Track => "one",
                },
            )),
            Message::Loop(next_loop(looping)),
        ),
    ]
    .spacing(8.)
    .into()
}

/// The media panel in pad layout, centred under the pad bar.
pub fn view<'a>(m: &'a Media, ctx: &'a Ctx) -> Element<'a, Message> {
    let body: Element<'a, Message> = match m.active() {
        Some(p) => playing(m, p, ctx),
        None => column![
            haiiro_iced::body("Nothing is playing.").size(pp::MD),
            haiiro_iced::body("Start something in spotify, cider, a browser or mpv.")
                .ink(Ink::Muted)
                .wrap()
                .width(Length::Fill),
        ]
        .spacing(10.)
        .into(),
    };
    let window = pp::frame("hecate: ~/media", WIDTH, body, &[], &actions(m), pp::kind(ctx));
    let shown = Pixelate::new(window, m.open)
        .reduced_motion(common::reduced_motion(ctx))
        .on_closed(Message::Closed);
    stack![
        common::veil(false, m.open.then_some(Message::Close)),
        container(shown)
            .padding(Padding {
                top: 70.,
                ..Padding::ZERO
            })
            .width(Length::Fill)
            .align_x(Alignment::Center),
    ]
    .into()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn repeat_cycles_like_the_desktop_toggle() {
        assert_eq!(next_loop(Loop::None), Loop::Playlist);
        assert_eq!(next_loop(Loop::Playlist), Loop::Track);
        assert_eq!(next_loop(Loop::Track), Loop::None);
    }
}
