//! The pad bar (the "pad bar" board): in gamepad mode the 40px text bar becomes 64px with
//! icons. Where you are on the left (the crumb: the open panel and its LB/RB pages, else
//! "desktop"), the clock in the middle (a new notification takes its place for 4 s), what senses
//! you and the status on the right with each pad last (player number, pad icon, four battery cells that turn love
//! under 20%), then the shell button's hint. Workspaces, the window title, the tray and the
//! keyboard layout go: a pad can't act on them.

use std::time::{Duration, Instant};

use haiiro_iced::iced;
use haiiro_iced::pad::{self, Glyph, Icon, Kind, Scale};
use haiiro_iced::tokens::Ink;
use iced::widget::{Row, Space, container, row};
use iced::{Alignment, Element, Length, Padding};

use super::{Bar, Message, fmt, senses};
use crate::core::panel::Ctx;
use crate::panels::pad as pp;
use crate::services::gamepad::{self, Battery};
use crate::services::network::WifiStatus;

/// How long a new notification replaces the clock.
pub const FLASH: Duration = Duration::from_secs(4);
/// A pad's cells turn love under this.
pub const LOW: u8 = 20;

/// How many of the four battery cells are lit, and whether the pad is low. `None`: no level
/// to show (wired, or not known yet).
pub fn cells(b: Battery) -> Option<(usize, bool)> {
    let pct = match b {
        Battery::Discharging(p) | Battery::Charging(p) => p,
        Battery::Full => 100,
        Battery::Wired | Battery::Unknown => return None,
    };
    let lit = (pct as usize).div_ceil(25).clamp(1, 4);
    Some((lit, pct < LOW && !matches!(b, Battery::Charging(_))))
}

fn boxed<'a>(content: Element<'a, Message>, fill: Option<Ink>, border: Option<Ink>) -> Element<'a, Message> {
    container(content)
        .style(move |_| container::Style {
            background: fill.map(|i| i.color().into()),
            border: iced::Border {
                color: border.map_or(iced::Color::TRANSPARENT, Ink::color),
                width: if border.is_some() { 2. } else { 0. },
                radius: 0.into(),
            },
            ..Default::default()
        })
        .into()
}

fn battery<'a>(b: Battery) -> Element<'a, Message> {
    let Some((lit, low)) = cells(b) else {
        let word = if b == Battery::Wired { "wired" } else { "--" };
        return haiiro_iced::body(word).ink(Ink::Subtle).into();
    };
    let ink = if low { Ink::Love } else { Ink::Foam };
    Row::with_children((0..4).map(|i| {
        let fill = (i < lit).then_some(ink);
        boxed(
            Space::new().width(8.).height(22.).into(),
            fill,
            Some(if i < lit { ink } else { Ink::Subtle }),
        )
    }))
    .spacing(3.)
    .into()
}

fn pad_cell<'a>(p: &gamepad::Pad) -> Element<'a, Message> {
    let low = cells(p.battery).is_some_and(|(_, low)| low);
    row![
        boxed(
            container(haiiro_iced::body(p.player.to_string()).size(pp::SM))
                .padding(Padding::from([2., 5.]))
                .into(),
            Some(Ink::Pine),
            None,
        ),
        pp::icon(Icon::Pad, if low { Ink::Love } else { Ink::Text }),
        battery(p.battery),
    ]
    .spacing(10.)
    .align_y(Alignment::Center)
    .into()
}

fn crumb<'a>(c: Option<pp::Crumb>, kind: Kind) -> Element<'a, Message> {
    let Some(c) = c else {
        return row![
            pp::icon(Icon::Home, Ink::Muted),
            haiiro_iced::body("desktop").size(pp::MD).ink(Ink::Muted),
        ]
        .spacing(12.)
        .align_y(Alignment::Center)
        .into();
    };
    let here = boxed(
        container(
            row![
                pp::icon(c.icon, Ink::Text),
                haiiro_iced::body(c.name).size(pp::MD),
            ]
            .spacing(12.)
            .align_y(Alignment::Center),
        )
        .padding(Padding::from([8., 14.]))
        .into(),
        Some(Ink::Overlay),
        None,
    );
    if c.pages.is_empty() {
        return here;
    }
    let ink = Ink::Subtle.color();
    let mut pages = Row::new().spacing(10.).align_y(Alignment::Center);
    pages = pages.push(pad::glyph_ink(Glyph::Lb, Scale::X1, ink));
    for (i, name) in c.pages.iter().enumerate() {
        if i > 0 {
            pages = pages.push(haiiro_iced::body("·").ink(Ink::Muted));
        }
        pages = pages.push(haiiro_iced::body(*name).size(pp::SM).ink(if i == c.page {
            Ink::Text
        } else {
            Ink::Subtle
        }));
    }
    pages = pages.push(pad::glyph_ink(Glyph::Rb, Scale::X1, ink));
    let _ = kind;
    row![here, pages].spacing(20.).align_y(Alignment::Center).into()
}

impl Bar {
    /// The newest notification while it still replaces the clock.
    pub(super) fn flash(&self, now: Instant) -> Option<&crate::services::notifications::Notification> {
        let (id, at) = self.pad_flash?;
        if now.duration_since(at) >= FLASH {
            return None;
        }
        self.notes.list.iter().find(|n| n.id == id)
    }

    /// The pad bar on one output.
    pub(super) fn pad_view<'a>(&'a self, ctx: &'a Ctx) -> Element<'a, Message> {
        let cfg = &ctx.config;
        let kind = pp::kind(ctx);
        let left = row![
            haiiro_iced::body("✻").size(pp::MD).ink(Ink::Pine),
            crumb(self.pad_crumb.clone(), kind),
        ]
        .spacing(20.)
        .align_y(Alignment::Center);

        let middle: Element<'a, Message> = match self.flash(Instant::now()) {
            Some(n) => {
                let text = if n.summary.is_empty() {
                    crate::panels::notify::plain(&n.body)
                } else if n.app_name.is_empty() {
                    crate::panels::notify::plain(&n.summary)
                } else {
                    format!("{}: {}", n.app_name, crate::panels::notify::plain(&n.summary))
                };
                row![
                    pp::icon(Icon::Bell, Ink::Gold),
                    haiiro_iced::body(fmt::one_line(&text)).size(pp::MD).truncate(),
                ]
                .spacing(16.)
                .align_y(Alignment::Center)
                .into()
            }
            None => {
                let format = fmt::clock_format(&cfg.time.format, cfg.time.second_precision);
                row![
                    haiiro_iced::body(fmt::qt_format(&self.now, &format).to_lowercase()).size(32.),
                    haiiro_iced::body(fmt::qt_format(&self.now, "ddd d MMM").to_lowercase())
                        .size(pp::SM)
                        .ink(Ink::Muted),
                ]
                .spacing(16.)
                .align_y(Alignment::Center)
                .into()
            }
        };

        let mut right = Row::new().spacing(28.).align_y(Alignment::Center);
        let entries = self.sense_entries(ctx);
        if !entries.is_empty() {
            right = right.push(senses::strip(&entries, senses::Scale::PAD));
        }
        if let Some(sink) = self.audio.sink() {
            let (word, ink) = if sink.mute {
                ("mute".to_owned(), Ink::Muted)
            } else {
                (format!("{:.0}", sink.volume * 100.), Ink::Text)
            };
            right = right.push(
                row![
                    pp::icon(Icon::Volume, ink),
                    haiiro_iced::body(word).size(pp::MD).ink(ink)
                ]
                .spacing(8.)
                .align_y(Alignment::Center),
            );
        }
        let online = self.network.ethernet
            || (self.network.wifi_status != WifiStatus::Disabled && !self.network.network_name.is_empty());
        right = right.push(pp::icon(Icon::Wifi, if online { Ink::Text } else { Ink::Muted }));
        let unread = self.notes.unread;
        let mut bell = Row::new().spacing(8.).align_y(Alignment::Center).push(pp::icon(
            Icon::Bell,
            if unread > 0 { Ink::Love } else { Ink::Muted },
        ));
        if unread > 0 {
            bell = bell.push(haiiro_iced::body(unread.to_string()).size(pp::MD).ink(Ink::Love));
        }
        right = right.push(bell);
        for p in &self.pads.pads {
            right = right.push(pad_cell(p));
        }
        let shell = if kind == Kind::X360 {
            Glyph::Shell360
        } else {
            Glyph::Shell
        };
        right = right.push(
            row![
                pad::glyph(shell, Scale::X1),
                haiiro_iced::body("hold").size(pp::MD),
            ]
            .spacing(8.)
            .align_y(Alignment::Center),
        );

        let bar = row![
            container(left).width(Length::Fill).align_x(Alignment::Start),
            container(middle).align_x(Alignment::Center),
            container(right).width(Length::Fill).align_x(Alignment::End),
        ]
        .spacing(32.)
        .align_y(Alignment::Center);
        iced::widget::column![
            container(bar)
                .width(Length::Fill)
                .height(pp::BAR - 3.)
                .padding(Padding::from([0., 28.]))
                .align_y(Alignment::Center)
                .style(|_| container::Style {
                    background: Some(Ink::Surface.color().into()),
                    ..Default::default()
                }),
            container(Space::new().height(3.).width(Length::Fill)).style(|_| container::Style {
                background: Some(Ink::Overlay.color().into()),
                ..Default::default()
            }),
        ]
        .into()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn battery_cells() {
        assert_eq!(cells(Battery::Discharging(100)), Some((4, false)));
        assert_eq!(cells(Battery::Discharging(60)), Some((3, false)));
        assert_eq!(cells(Battery::Discharging(19)), Some((1, true)));
        assert_eq!(cells(Battery::Charging(10)), Some((1, false)));
        assert_eq!(cells(Battery::Discharging(0)), Some((1, true)));
        assert_eq!(cells(Battery::Full), Some((4, false)));
        assert_eq!(cells(Battery::Wired), None);
    }
}
