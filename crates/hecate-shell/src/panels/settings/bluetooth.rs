//! Ley's Settings › bluetooth (portal plan part 10c, D0's LeyBluetooth board): the adapter
//! (power, the name others see, visible for three minutes), then the devices grouped as
//! connected, paired and nearby, with their kind and battery. Enter connects, disconnects or
//! pairs; `p` the audio profile (A2DP / HFP, through the audio service), `t` trust, `b` block,
//! `r` rename, `D` forget. The pairing questions are the `pairing` panel's shell dialogs (W1), so
//! they show with Settings closed too. Discovery runs only while this page is up.

use haiiro_iced::iced;
use haiiro_iced::tokens::{CH, Role};
use haiiro_iced::{Ink, InkButton, caption, deco, draw, text};
use iced::widget::{Column, Space, container, row};
use iced::{Alignment, Element, Length, Rectangle, Task};

use super::network::{Action, AskWhat, Ley, LeyMsg, LeyPage, bt};
use crate::services::audio::{self, Audio};
use crate::services::bluetooth::{self, Device, Kind};
use crate::services::hub::{Handle, Status};

/// Where a device sits on the page.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Group {
    Connected,
    Paired,
    Nearby,
}

/// An audio card's profiles Ley offers: A2DP (music) and HFP/HSP (the microphone).
pub fn offered(profiles: &[String]) -> Vec<String> {
    profiles
        .iter()
        .filter(|p| p.starts_with("a2dp") || p.starts_with("headset") || p.starts_with("handsfree"))
        .cloned()
        .collect()
}

/// A profile in the page's words.
pub fn profile_word(p: &str) -> &'static str {
    if p.starts_with("a2dp") {
        "a2dp"
    } else if p.starts_with("headset") || p.starts_with("handsfree") {
        "hfp"
    } else if p == "off" {
        "off"
    } else {
        "other"
    }
}

fn kind_word(k: Kind) -> &'static str {
    match k {
        Kind::Audio => "audio",
        Kind::Keyboard => "keyboard",
        Kind::Mouse => "mouse",
        Kind::Gamepad => "gamepad",
        Kind::Phone => "phone",
        Kind::Computer => "computer",
        Kind::Watch => "watch",
        Kind::Printer => "printer",
        Kind::Other => "",
    }
}

/// A battery as a 64px bar and its percentage, love under 20%.
fn battery<'a>(level: u8) -> Element<'a, LeyMsg> {
    let ink = if level < 20 { Ink::Gold } else { Ink::Text };
    let bar = deco(Space::new().width(64).height(10))
        .width(64)
        .height(10)
        .under(move |r, b| {
            draw::outline(r, b, 1., Ink::Subtle);
            let w = ((b.width - 4.) * f32::from(level.min(100)) / 100.).round();
            draw::rect(
                r,
                Rectangle {
                    x: b.x + 2.,
                    y: b.y + 2.,
                    width: w,
                    height: b.height - 4.,
                },
                ink,
            );
        });
    row![bar, text(Role::Body, format!("{level}%")).ink(Ink::Text)]
        .spacing(CH)
        .align_y(Alignment::Center)
        .into()
}

impl Ley {
    /// The devices in page order, with their group.
    pub fn bt_rows(&self) -> Vec<(Group, &Device)> {
        let mut v: Vec<(Group, &Device)> = self
            .bt
            .connected()
            .into_iter()
            .map(|d| (Group::Connected, d))
            .collect();
        v.extend(
            self.bt
                .paired_not_connected()
                .into_iter()
                .map(|d| (Group::Paired, d)),
        );
        v.extend(self.bt.unpaired().into_iter().map(|d| (Group::Nearby, d)));
        v
    }

    pub(super) fn bt_meta(&self) -> String {
        if !self.bt.available() {
            return "none".into();
        }
        if !self.bt.enabled() {
            return "off".into();
        }
        match self.bt.connected().len() {
            0 => format!("{} paired", self.bt.devices.iter().filter(|d| d.paired).count()),
            1 => "1 device".into(),
            n => format!("{n} devices"),
        }
    }

    pub(super) fn bt_actions(&self) -> Vec<Action> {
        let row = self
            .bt_rows()
            .get(self.row(LeyPage::Bluetooth))
            .map(|(g, d)| (*g, d.is_connected()));
        let enter = match row {
            Some((_, true)) => "disconnect",
            Some((Group::Nearby, _)) => "pair",
            _ => "connect",
        };
        let mut v = vec![Action {
            key: '\n',
            label: enter,
        }];
        if let Some((_, d)) = self.bt_rows().get(self.row(LeyPage::Bluetooth))
            && d.kind() == Kind::Audio
            && d.is_connected()
        {
            v.push(Action {
                key: 'p',
                label: "profile",
            });
        }
        v.extend([
            Action {
                key: 't',
                label: "trust",
            },
            Action {
                key: 'b',
                label: "block",
            },
            Action {
                key: 'r',
                label: "rename",
            },
            Action {
                key: 'D',
                label: "forget",
            },
            Action {
                key: 'o',
                label: "power on/off",
            },
            Action {
                key: 'v',
                label: "visible to others",
            },
            Action {
                key: 'R',
                label: "rename this pc",
            },
        ]);
        v
    }

    /// The card of a connected audio device, by its address.
    fn card_of(&self, d: &Device) -> Option<&audio::Card> {
        self.audio
            .cards
            .iter()
            .find(|c| c.bluez_address.eq_ignore_ascii_case(&d.address))
    }

    pub(super) fn bt_act(&mut self, c: char) -> Task<LeyMsg> {
        let dev = self
            .bt_rows()
            .get(self.row(LeyPage::Bluetooth))
            .map(|(g, d)| (*g, (*d).clone()));
        match c {
            'o' => {
                bt().send(bluetooth::Command::TogglePower);
                return Task::none();
            }
            'v' => {
                let on = self.bt.adapter().is_some_and(|a| a.discoverable);
                bt().send(bluetooth::Command::SetDiscoverable(!on));
                return Task::none();
            }
            'R' => return self.bt_rename(String::new()),
            _ => {}
        }
        let Some((group, d)) = dev else {
            return Task::none();
        };
        match c {
            '\n' => {
                let cmd = match group {
                    Group::Connected => bluetooth::Command::Disconnect(d.path.clone()),
                    Group::Paired => bluetooth::Command::Connect(d.path.clone()),
                    Group::Nearby => bluetooth::Command::Pair(d.path.clone()),
                };
                bt().send(cmd);
            }
            'p' => {
                let Some(card) = self.card_of(&d) else {
                    self.bt_say("no audio profiles for this device yet", Ink::Gold);
                    return Task::none();
                };
                let offered = offered(&card.profiles);
                if offered.len() < 2 {
                    self.bt_say("this device has one profile", Ink::Subtle);
                    return Task::none();
                }
                let now = offered
                    .iter()
                    .position(|p| *p == card.active_profile)
                    .unwrap_or(0);
                let next = offered[(now + 1) % offered.len()].clone();
                Handle::<Audio>::get().send(audio::Command::SetCardProfile {
                    card: card.name.clone(),
                    profile: next.clone(),
                });
                self.bt_say(
                    format!(
                        "{} on {}",
                        d.name,
                        match profile_word(&next) {
                            "a2dp" => "a2dp: music, no microphone",
                            "hfp" => "hfp: the microphone, phone sound",
                            w => w,
                        }
                    ),
                    Ink::Subtle,
                );
            }
            't' => bt().send(bluetooth::Command::SetTrusted(d.path.clone(), !d.trusted)),
            'b' => bt().send(bluetooth::Command::SetBlocked(d.path.clone(), !d.blocked)),
            'r' => return self.bt_rename(d.path.clone()),
            'D' if self.arm(&d.path, &d.name) => {
                bt().send(bluetooth::Command::Forget(d.path.clone()));
                self.bt_say(format!("forgot {}", d.name), Ink::Subtle);
            }
            _ => {}
        }
        Task::none()
    }

    fn bt_say(&mut self, words: impl Into<String>, ink: Ink) {
        self.said = Some((words.into(), ink));
    }

    fn bt_rename(&mut self, path: String) -> Task<LeyMsg> {
        let value = if path.is_empty() {
            self.bt.adapter().map(|a| a.name.clone()).unwrap_or_default()
        } else {
            self.bt.device(&path).map(|d| d.name.clone()).unwrap_or_default()
        };
        self.ask = Some(super::network::Ask {
            caret: value.len(),
            what: AskWhat::Rename(path),
            value,
            secret: false,
            shown: false,
        });
        self.typing = Some(super::network::Typing::Ask);
        if self.pad_mode {
            self.keyboard.open();
        }
        Task::batch([
            crate::panels::common::focus(super::network::FIELD_ID),
            iced::widget::operation::move_cursor_to_end(iced::widget::Id::new(super::network::FIELD_ID)),
        ])
    }

    pub(super) fn bt_view<'a>(&'a self) -> Element<'a, LeyMsg> {
        let s = &self.bt;
        if let Status::Unavailable(e) = &s.status {
            return haiiro_iced::shell::narration(format!("BlueZ can't be reached: {e}"), true);
        }
        let Some(a) = s.adapter() else {
            return haiiro_iced::shell::narration("No Bluetooth adapter on this machine.", false);
        };
        let mut col = Column::new().spacing(4.).width(Length::Fill);
        let head = row![
            text(Role::Body, "power").ink(Ink::Subtle),
            onoff(a.powered, 'o'),
            Space::new().width(CH * 3.),
            text(Role::Body, "visible to others").ink(Ink::Subtle),
            onoff(a.discoverable, 'v'),
            caption(if a.discoverable {
                "on while you pair from the other side"
            } else {
                "on for 3 min while you pair from the other side"
            })
            .ink(Ink::InkMuted),
            Space::new().width(Length::Fill),
            InkButton::new("rename R")
                .ink(Ink::HighlightHigh)
                .on_press(LeyMsg::Act('R')),
        ]
        .spacing(CH)
        .align_y(Alignment::Center);
        let title: Element<'a, LeyMsg> = row![
            text(Role::Body, "ᛒ").ink(Ink::Foam),
            text(Role::Body, a.name.clone())
        ]
        .spacing(CH)
        .into();
        col = col.push(
            deco(
                Column::new()
                    .spacing(8.)
                    .push(
                        row![
                            title,
                            Space::new().width(Length::Fill),
                            caption(a.address.clone()).ink(Ink::InkMuted)
                        ]
                        .align_y(Alignment::Center),
                    )
                    .push(head),
            )
            .width(Length::Fill)
            .padding([8., 16.])
            .under(|r, b| draw::outline(r, b, 1., Ink::HighlightMed)),
        );
        if let Err(e) = &s.agent {
            col = col.push(
                caption(format!(
                    "No pairing agent ({e}): devices that ask for a PIN can't pair."
                ))
                .ink(Ink::Gold),
            );
        }
        if !a.powered {
            col = col.push(
                container(caption("Bluetooth is off: o turns it on.").ink(Ink::Subtle)).padding([12., 8.]),
            );
            return col.into();
        }
        let sel = self.row(LeyPage::Bluetooth);
        let mut last: Option<Group> = None;
        // by device: while it looks for more, they come in between the ones that are there
        let mut lines: Vec<(&str, Element<'a, LeyMsg>)> = Vec::new();
        for (i, (g, d)) in self.bt_rows().into_iter().enumerate() {
            if last != Some(g) {
                let (words, aside) = match g {
                    Group::Connected => ("connected", ""),
                    Group::Paired => ("paired", ""),
                    Group::Nearby => ("nearby", if a.discovering { "looking…" } else { "" }),
                };
                lines.push((
                    words,
                    row![
                        text(Role::Body, words).ink(Ink::Foam),
                        caption(aside).ink(Ink::InkMuted)
                    ]
                    .spacing(CH * 2.)
                    .padding([10., 0.])
                    .into(),
                ));
                last = Some(g);
            }
            lines.push((&d.path, self.bt_line(i == sel, i, g, d)));
        }
        col = col.push(haiiro_iced::by_id(lines).spacing(4.).width(Length::Fill));
        if self.bt_rows().iter().all(|(g, _)| *g != Group::Nearby) {
            col = col.push(
                row![
                    text(Role::Body, "nearby").ink(Ink::Foam),
                    caption(if a.discovering { "looking…" } else { "" }).ink(Ink::InkMuted)
                ]
                .spacing(CH * 2.)
                .padding([10., 0.]),
            );
        }
        col.into()
    }

    fn bt_line<'a>(&'a self, selected: bool, i: usize, g: Group, d: &'a Device) -> Element<'a, LeyMsg> {
        let name_ink = if d.name_is_address() {
            Ink::Subtle
        } else {
            Ink::Text
        };
        let status: Element<'a, LeyMsg> = match g {
            Group::Nearby => InkButton::new("pair").gold().on_press(LeyMsg::Click(i)).into(),
            Group::Connected => match self.card_of(d).filter(|c| offered(&c.profiles).len() > 1) {
                Some(c) => row![
                    text(Role::Body, profile_word(&c.active_profile)).ink(Ink::Foam),
                    haiiro_iced::keycap("p")
                ]
                .spacing(CH)
                .align_y(Alignment::Center)
                .into(),
                None => text(Role::Body, if d.busy { "…" } else { "connected" })
                    .ink(Ink::Foam)
                    .into(),
            },
            Group::Paired => {
                let (w, ink) = if d.blocked {
                    ("blocked", Ink::Love)
                } else if d.busy {
                    ("connecting…", Ink::Subtle)
                } else if d.rssi.is_none() {
                    ("out of reach", Ink::Subtle)
                } else if d.trusted {
                    ("trusted", Ink::Subtle)
                } else {
                    ("in reach", Ink::Subtle)
                };
                text(Role::Body, w).ink(ink).into()
            }
        };
        let batt: Element<'a, LeyMsg> = match d.battery {
            Some(b) => battery(b),
            None => Space::new().into(),
        };
        let cells = row![
            container(text(Role::Body, "ᛒ").ink(Ink::Subtle)).width(Length::Fixed(24.)),
            container(text(Role::Body, d.name.clone()).ink(name_ink).truncate())
                .width(Length::FillPortion(3)),
            container(text(Role::Body, kind_word(d.kind())).ink(Ink::Subtle)).width(Length::FillPortion(1)),
            container(batt).width(Length::Fixed(130.)),
            container(container(status).align_right(Length::Fill)).width(Length::FillPortion(1)),
        ]
        .align_y(Alignment::Center);
        let marker = text(Role::Body, if selected { "»" } else { "" })
            .ink(Ink::Rose)
            .width(CH * 2.);
        let r = row![marker, cells].align_y(Alignment::Center).padding([6., 8.]);
        let band = deco(r).width(Length::Fill).under(move |rd, b| {
            if selected {
                draw::rect(rd, b, Ink::Overlay);
            }
        });
        haiiro_iced::card(&d.path, band).on_press(LeyMsg::Click(i)).into()
    }
}

/// A switch whose `key` turns it over: the word it already says does nothing.
fn onoff<'a>(on: bool, key: char) -> Element<'a, LeyMsg> {
    haiiro_iced::segmented(["off", "on"], usize::from(on), move |to| {
        if to == usize::from(on) {
            LeyMsg::Nothing
        } else {
            LeyMsg::Act(key)
        }
    })
}

#[cfg(test)]
mod tests {
    use haiiro_iced::iced::{Event, Point, mouse};

    use super::*;

    #[test]
    fn profiles_offered_and_named() {
        let p: Vec<String> = [
            "off",
            "a2dp-sink",
            "a2dp-sink-aac",
            "headset-head-unit",
            "handsfree_head_unit",
        ]
        .into_iter()
        .map(String::from)
        .collect();
        assert_eq!(offered(&p).len(), 4);
        assert_eq!(profile_word("a2dp-sink-aac"), "a2dp");
        assert_eq!(profile_word("headset-head-unit-msbc"), "hfp");
        assert_eq!(profile_word("off"), "off");
    }

    #[test]
    fn rows_are_grouped() {
        let dev = |name: &str, paired: bool, connected: bool| Device {
            path: format!("/org/bluez/hci0/dev_{name}"),
            name: name.into(),
            paired,
            connected,
            ..Device::default()
        };
        let state = bluetooth::State {
            devices: vec![
                dev("JBL Flip 6", false, false),
                dev("MX Master 3", true, false),
                dev("AirPods", true, true),
            ],
            ..Default::default()
        };
        let l = Ley {
            bt: std::sync::Arc::new(state),
            ..Ley::default()
        };
        let rows: Vec<(Group, &str)> = l
            .bt_rows()
            .into_iter()
            .map(|(g, d)| (g, d.name.as_str()))
            .collect();
        assert_eq!(
            rows,
            vec![
                (Group::Connected, "AirPods"),
                (Group::Paired, "MX Master 3"),
                (Group::Nearby, "JBL Flip 6")
            ]
        );
    }

    /// "visible to others" clicked on the word it already says must not turn it over.
    #[test]
    fn a_click_on_the_word_that_is_lit_changes_nothing() {
        let click = |on: bool, word: usize| {
            let mut ui = haiiro_iced::testing::Ui::new(onoff(on, 'v'));
            let at = Point::new(CH * if word == 0 { 2.5 } else { 7.5 }, 8.);
            let said = ui.send_at(
                mouse::Cursor::Available(at),
                &[
                    Event::Mouse(mouse::Event::CursorMoved { position: at }),
                    Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left)),
                    Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left)),
                ],
            );
            assert!(!said.is_empty(), "{on} {word}: the click missed");
            said.iter().any(|m| matches!(m, LeyMsg::Act('v')))
        };
        assert!(!click(false, 0));
        assert!(click(false, 1));
        assert!(click(true, 0));
        assert!(!click(true, 1));
    }
}
