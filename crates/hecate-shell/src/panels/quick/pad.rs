//! The quick panel's pad layout (the "quick, by pad" board): one column of 64px toggle rows
//! (wifi, bluetooth, game mode, do not disturb, mic), then volume and brightness, which the
//! triggers step by 5% while focused. X on wifi or bluetooth opens its list in place, as a long
//! press does on the desktop; the Wi-Fi password is typed on the keyboard (part 9).
//! Notifications and the calendar leave this panel in pad mode.

use haiiro_iced::iced;
use haiiro_iced::pad::{self, Actions, Glyph, Icon, Look, Scale};
use haiiro_iced::tokens::Ink;
use haiiro_iced::{Pixelate, Slider, TextInput};
use iced::widget::{Column, Space, column, container, mouse_area, row, stack};
use iced::{Alignment, Element, Length, Padding};

use super::{Chip, Knob, ListKind, Message, Quick, WIFI_FIELD};
use crate::core::panel::Ctx;
use crate::panels::common;
use crate::panels::pad as pp;
use crate::services::network::WifiStatus;

/// The pad layout's width (the board's frame).
pub const WIDTH: f32 = 720.;
const GAP: f32 = 24.;

pub const WIFI: &str = "quick-wifi";
pub const BLUETOOTH: &str = "quick-bluetooth";
pub const GAME_MODE: &str = "quick-gamemode";
pub const DND: &str = "quick-dnd";
pub const MIC: &str = "quick-mic";
pub const VOLUME: &str = "quick-volume";
pub const BRIGHTNESS: &str = "quick-brightness";

/// The list a toggle row opens with X.
pub fn list_of(id: &pad::Id) -> Option<ListKind> {
    match id.as_str() {
        WIFI => Some(ListKind::Wifi),
        BLUETOOTH => Some(ListKind::Bluetooth),
        _ => None,
    }
}

/// Where a slider steps to from `v` (LT: -1, RT: +1), 5% at a time.
pub fn stepped(v: f32, dir: i8) -> f32 {
    (v + 5. * dir as f32).clamp(0., 100.)
}

/// Whether the Wi-Fi password field has the keyboard.
pub fn typing(q: &Quick) -> bool {
    q.open && q.list == Some(ListKind::Wifi) && q.net.asking_password.is_some()
}

pub fn actions(q: &Quick) -> Actions {
    match q.list {
        Some(_) if typing(q) => Actions::new().b("leave the field"),
        Some(ListKind::Bluetooth) => Actions::new().a("connect").b("back"),
        Some(_) => Actions::new().a("connect").b("back"),
        None => {
            let a = Actions::new().a("toggle").b("back").triggers("adjust");
            if q.pad.focused().and_then(list_of).is_some() {
                a.x("open list")
            } else {
                a
            }
        }
    }
}

fn toggle<'a>(
    q: &'a Quick,
    id: &'static str,
    icon: Icon,
    label: &'static str,
    meta: Option<String>,
    (on, word): (bool, &'static str),
    chip: Chip,
) -> Element<'a, Message> {
    let mut it = q
        .pad
        .item(
            id,
            pp::row_content(
                Some(icon),
                label,
                Ink::Text,
                meta.map(|m| (m, Ink::Foam)),
                Some(pp::state_box(on, word)),
            ),
        )
        .look(Look::Row)
        .on_a(Message::Toggle(chip));
    if let Some(kind) = list_of(&pad::Id::new(id)) {
        it = it.on_x(Message::Open(kind));
    }
    it.into()
}

fn on_off(on: bool) -> (bool, &'static str) {
    (on, if on { "on" } else { "off" })
}

fn slider<'a>(
    q: &'a Quick,
    id: &'static str,
    name: &'static str,
    detail: String,
    value: Option<f32>,
    knob: Knob,
) -> Element<'a, Message> {
    let shown = match q.drag {
        Some((k, v)) if k == knob => v,
        _ => value.unwrap_or(0.),
    };
    let number = value.map_or("--".to_owned(), |_| format!("{shown:.0}"));
    let muted = Ink::Subtle.color();
    let content = column![
        row![
            haiiro_iced::body(name).size(pp::MD),
            haiiro_iced::body(detail).ink(Ink::Muted).truncate(),
            Space::new().width(Length::Fill),
            haiiro_iced::body(number).size(pp::MD).ink(Ink::Subtle),
        ]
        .spacing(12.)
        .align_y(Alignment::Center),
        row![
            pad::glyph_ink(Glyph::Lt, Scale::X1, muted),
            Slider::new(0.0..=100.0, shown, move |v| Message::Slide(knob, v))
                .step(1.)
                .disabled(value.is_none())
                .on_release(Message::SlideEnd),
            pad::glyph_ink(Glyph::Rt, Scale::X1, muted),
        ]
        .spacing(16.)
        .align_y(Alignment::Center),
    ]
    .spacing(12.);
    q.pad
        .item(id, container(content).padding(Padding::from([10., 20.])))
        .look(Look::Row)
        .on_step(
            Message::PadSlide(knob, stepped(shown, -1)),
            Message::PadSlide(knob, stepped(shown, 1)),
        )
        .into()
}

fn main<'a>(q: &'a Quick, ctx: &Ctx) -> Element<'a, Message> {
    let wifi_on = q.net.wifi_status != WifiStatus::Disabled;
    let net_name = (wifi_on && !q.net.network_name.is_empty()).then(|| q.net.network_name.clone());
    let bt_count = q.bt.friendly().iter().filter(|d| d.is_connected()).count();
    let bt_meta = (q.bt.enabled() && bt_count > 0).then(|| match bt_count {
        1 => "1 device".to_owned(),
        n => format!("{n} devices"),
    });
    let mic_muted = q.audio.source().is_some_and(|s| s.mute);
    let sink = q.audio.sink();
    // a ringing alarm on top: its window takes only the pointer, so the pad answers it here
    let ringing = q.alarms.state.ringing.first().map(|r| {
        crate::services::schedule::ringing_window(
            r,
            q.alarms.state.ringing.len() - 1,
            q.now_ms,
            &ctx.config.schedule,
            Message::Alarm(super::alarm::Message::Snooze(r.id)),
            Message::Alarm(super::alarm::Message::Stop(r.id)),
        )
    });
    let toggles = column![
        toggle(q, WIFI, Icon::Wifi, "wifi", net_name, on_off(wifi_on), Chip::Wifi),
        toggle(
            q,
            BLUETOOTH,
            Icon::Bluetooth,
            "bluetooth",
            bt_meta,
            on_off(q.bt.enabled()),
            Chip::Bluetooth
        ),
        toggle(
            q,
            GAME_MODE,
            Icon::Gamemode,
            "game mode",
            None,
            on_off(q.game_mode),
            Chip::GameMode
        ),
        toggle(
            q,
            DND,
            Icon::Bell,
            "do not disturb",
            None,
            on_off(q.notes.silent),
            Chip::Dnd
        ),
        toggle(
            q,
            MIC,
            Icon::Mic,
            "mic",
            None,
            (!mic_muted, if mic_muted { "muted" } else { "live" }),
            Chip::Mic
        ),
        pp::rule(),
        slider(
            q,
            VOLUME,
            "volume",
            sink.map(|n| n.description.to_lowercase()).unwrap_or_default(),
            sink.map(|n| (n.volume * 100.) as f32),
            Knob::Volume,
        ),
        slider(
            q,
            BRIGHTNESS,
            "brightness",
            String::new(),
            q.brightness(ctx).map(|b| (b * 100.) as f32),
            Knob::Brightness,
        ),
    ]
    .spacing(8.);
    iced::widget::Column::new()
        .push(ringing)
        .push(toggles)
        .spacing(8.)
        .into()
}

fn wifi_list<'a>(q: &'a Quick) -> Element<'a, Message> {
    let mut col = Column::new().spacing(8.);
    let mut aps: Vec<_> = q.net.access_points.iter().collect();
    aps.sort_by(|a, b| b.active.cmp(&a.active).then(b.strength.cmp(&a.strength)));
    for ap in aps.into_iter().take(8) {
        let connecting = q.net.connecting.as_deref() == Some(ap.ssid.as_str()) && !ap.active;
        let meta = format!(
            "{}{} · {}%",
            if connecting {
                "connecting · "
            } else if ap.active {
                "connected · "
            } else {
                ""
            },
            if ap.security.is_empty() { "open" } else { "secured" },
            ap.strength
        );
        let name = if ap.ssid.is_empty() {
            "hidden network".to_owned()
        } else {
            ap.ssid.clone()
        };
        let ink = if ap.active { Ink::Foam } else { Ink::Text };
        let mut it = q
            .pad
            .item(
                format!("quick-ap-{}", ap.ssid),
                pp::row_content(Some(Icon::Wifi), name, ink, Some((meta, Ink::Muted)), None),
            )
            .look(Look::Row);
        if !connecting {
            it = it.on_a(Message::WifiTap(ap.ssid.clone()));
        }
        col = col.push(it);
        if q.net.asking_password.as_deref() == Some(ap.ssid.as_str()) {
            // part 9: the field takes the real keyboard; the pad focus stays on the network
            col = col.push(pad::frame(
                container(
                    TextInput::new(&q.wifi_password)
                        .id(WIFI_FIELD)
                        .secret()
                        .prompt("password", "")
                        .on_input(|text| Message::WifiPassword(text.into()))
                        .on_submit(Message::WifiSubmit),
                )
                .padding(Padding::from([14., 20.])),
                true,
                Look::Row,
            ));
        }
    }
    if q.net.access_points.is_empty() {
        col = col.push(
            haiiro_iced::body("Listening for networks...")
                .size(pp::MD)
                .ink(Ink::Muted),
        );
    }
    col.into()
}

fn bluetooth_list<'a>(q: &'a Quick) -> Element<'a, Message> {
    let mut col = Column::new().spacing(8.);
    let devices = q.bt.friendly();
    for d in devices.iter().take(8) {
        let connected = d.is_connected();
        let mut meta = Vec::new();
        if connected {
            meta.push("connected".to_owned());
        } else if d.paired {
            meta.push("paired".to_owned());
        }
        if let Some(b) = d.battery {
            meta.push(format!("{b}%"));
        }
        let name = if d.name.is_empty() {
            d.address.clone()
        } else {
            d.name.clone()
        };
        let ink = if connected { Ink::Foam } else { Ink::Text };
        let mut it = q
            .pad
            .item(
                format!("quick-bt-{}", d.path),
                pp::row_content(
                    Some(Icon::Bluetooth),
                    name,
                    ink,
                    Some((meta.join(" · "), Ink::Muted)),
                    None,
                ),
            )
            .look(Look::Row);
        if !d.busy {
            it = it.on_a(Message::BtTap(d.path.clone()));
        }
        col = col.push(it);
    }
    if devices.is_empty() {
        col = col.push(
            haiiro_iced::body("Nothing nearby is listening yet.")
                .size(pp::MD)
                .ink(Ink::Muted),
        );
    }
    col.into()
}

/// The quick panel in pad layout, on the right under the pad bar.
pub fn view<'a>(q: &'a Quick, ctx: &'a Ctx) -> Element<'a, Message> {
    let (label, body): (&str, Element<'a, Message>) = match q.list {
        Some(ListKind::Wifi) => ("hecate: ~/quick/wifi", wifi_list(q)),
        Some(ListKind::Bluetooth) => ("hecate: ~/quick/bluetooth", bluetooth_list(q)),
        // the other lists have no pad layout; B goes back from them
        Some(kind) => (
            "hecate: ~/quick",
            haiiro_iced::body(format!("{} has no pad layout. B goes back.", kind.title()))
                .ink(Ink::Muted)
                .into(),
        ),
        None => ("hecate: ~/quick", main(q, ctx)),
    };
    let keys: &[(&str, &str)] = if typing(q) {
        &[pp::TYPE_HINT, ("enter", "connect")]
    } else {
        &[]
    };
    let mut panel = pp::frame(label, WIDTH, body, keys, &actions(q), pp::kind(ctx));
    if haiiro_iced::access::scale() > 1. {
        panel = haiiro_iced::scroll(panel)
            .height(Length::Shrink)
            .width(WIDTH)
            .into();
    }
    let shown = Pixelate::new(panel, q.open)
        .reduced_motion(common::reduced_motion(ctx))
        .on_closed(Message::Closed);
    stack![
        mouse_area(Space::new().width(Length::Fill).height(Length::Fill)).on_press(Message::Close),
        container(mouse_area(shown).on_press(Message::Nop))
            .width(Length::Fill)
            .height(Length::Fill)
            .align_x(Alignment::End)
            .padding(Padding {
                top: GAP,
                right: GAP,
                bottom: GAP,
                left: 0.,
            }),
    ]
    .into()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn triggers_step_by_five_and_stop_at_the_ends() {
        assert_eq!(stepped(64., 1), 69.);
        assert_eq!(stepped(64., -1), 59.);
        assert_eq!(stepped(98., 1), 100.);
        assert_eq!(stepped(3., -1), 0.);
    }

    #[test]
    fn x_opens_lists_only_on_wifi_and_bluetooth() {
        assert_eq!(list_of(&WIFI.into()), Some(ListKind::Wifi));
        assert_eq!(list_of(&BLUETOOTH.into()), Some(ListKind::Bluetooth));
        assert_eq!(list_of(&GAME_MODE.into()), None);
    }

    #[test]
    fn hints_follow_what_is_shown() {
        let mut q = Quick {
            open: true,
            ..Default::default()
        };
        q.pad.set_focus(Some(WIFI.into()));
        let words: Vec<_> = actions(&q)
            .list(pad::Kind::One)
            .into_iter()
            .map(|(_, d)| d.to_owned())
            .collect();
        assert!(words.contains(&"open list".to_owned()));
        q.pad.set_focus(Some(DND.into()));
        let words: Vec<_> = actions(&q)
            .list(pad::Kind::One)
            .into_iter()
            .map(|(_, d)| d.to_owned())
            .collect();
        assert!(!words.contains(&"open list".to_owned()));
    }
}
