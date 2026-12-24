//! The list a long-pressed chip opens, in place of the sliders and notifications: « back, its
//! name, its own actions, then the list (`QuickList.qml` and `lists/`).

use haiiro_iced::iced::widget::{Column, Space, column, row};
use haiiro_iced::iced::{Alignment, Element, Length, Padding};
use haiiro_iced::tokens::Role;
use haiiro_iced::{Ink, InkButton, ListRow, Slider, body, caption, hr, label, scroll, text};

use super::{Knob, ListKind, Message, Quick, WIFI_FIELD};
use crate::core::panel::Ctx;
use crate::services::network::tailscale::Backend;
use crate::services::{audio, network::WifiStatus};

pub fn view<'a>(q: &'a Quick, kind: ListKind, ctx: &Ctx) -> Element<'a, Message> {
    let (actions, content) = match kind {
        ListKind::Wifi => (wifi_actions(q), wifi(q)),
        ListKind::Bluetooth => (bluetooth_actions(q), bluetooth(q)),
        ListKind::Vpn => (
            vec![
                InkButton::new("import")
                    .flat()
                    .on_press(Message::VpnImport)
                    .into(),
                InkButton::new("settings")
                    .flat()
                    .on_press(Message::Settings("vpn"))
                    .into(),
            ],
            vpn(q),
        ),
        ListKind::NightLight => (vec![], night_light(q, ctx)),
        ListKind::Sink | ListKind::Source => (
            vec![
                InkButton::new("mixer")
                    .flat()
                    .on_press(Message::MixerSettings)
                    .into(),
            ],
            audio_list(q, kind),
        ),
    };
    let mut head = haiiro_iced::iced::widget::Row::new()
        .spacing(12)
        .align_y(Alignment::Center)
        .push(InkButton::new("« back").flat().on_press(Message::Back))
        .push(label(kind.title()))
        .push(Space::new().width(Length::Fill));
    for a in actions {
        head = head.push(a);
    }
    column![head, hr(), content]
        .spacing(8)
        .height(Length::Fill)
        .into()
}

fn empty<'a>(words: &str) -> Element<'a, Message> {
    body(words.to_owned())
        .ink(Ink::Rose)
        .wrap()
        .width(Length::Fill)
        .into()
}

fn scrolled<'a>(rows: Vec<Element<'a, Message>>) -> Element<'a, Message> {
    scroll(Column::with_children(rows).width(Length::Fill).padding(Padding {
        right: 10.,
        ..Padding::ZERO
    }))
    .height(Length::Fill)
    .into()
}

// ── wifi ────────────────────────────────────────────────────────────────────────────────

fn wifi_actions<'a>(q: &Quick) -> Vec<Element<'a, Message>> {
    vec![
        InkButton::new(if q.net.scanning { "scanning" } else { "rescan" })
            .flat()
            .on_press(Message::Rescan)
            .into(),
        InkButton::new("settings")
            .flat()
            .on_press(Message::Settings(if q.net.ethernet {
                "ethernet"
            } else {
                "wifi"
            }))
            .into(),
    ]
}

fn wifi<'a>(q: &'a Quick) -> Element<'a, Message> {
    let mut rows: Vec<Element<'a, Message>> = Vec::new();
    if q.net.ethernet {
        let name = if q.net.network_name.is_empty() {
            String::new()
        } else {
            format!(": {}", q.net.network_name)
        };
        rows.push(
            body(format!("On a cable{name}."))
                .ink(Ink::Foam)
                .truncate()
                .width(Length::Fill)
                .into(),
        );
    }
    let mut aps: Vec<&crate::services::network::model::AccessPoint> = q.net.access_points.iter().collect();
    aps.sort_by(|a, b| b.active.cmp(&a.active).then(b.strength.cmp(&a.strength)));
    for ap in aps {
        let connecting = q.net.connecting.as_deref() == Some(ap.ssid.as_str()) && !ap.active;
        let secured = !ap.security.is_empty();
        let meta = format!(
            "{}{} · {}%",
            if connecting {
                "connecting · "
            } else if ap.active {
                "connected · "
            } else {
                ""
            },
            if secured { "secured" } else { "open" },
            ap.strength
        );
        let name = if ap.ssid.is_empty() {
            "hidden network".to_owned()
        } else {
            ap.ssid.clone()
        };
        let mut r = ListRow::new(name)
            .meta(meta)
            .selected(ap.active)
            .label_ink(if ap.active { Ink::Foam } else { Ink::Text })
            .disabled(connecting);
        if !connecting {
            r = r.on_press(Message::WifiTap(ap.ssid.clone()));
        }
        rows.push(r.into());
        if q.net.asking_password.as_deref() == Some(ap.ssid.as_str()) {
            rows.push(
                row![
                    Space::new().width(28),
                    haiiro_iced::TextInput::new(&q.wifi_password)
                        .id(WIFI_FIELD)
                        .secret()
                        .prompt("password", "")
                        .on_input(|text| Message::WifiPassword(text.into()))
                        .on_submit(Message::WifiSubmit),
                ]
                .into(),
            );
        }
    }
    if q.net.access_points.is_empty() && !q.net.ethernet {
        rows.push(empty(
            if q.net.scanning || q.net.wifi_status == WifiStatus::Disabled {
                "Listening for networks..."
            } else {
                "No networks in range."
            },
        ));
    }
    scrolled(rows)
}

// ── bluetooth ───────────────────────────────────────────────────────────────────────────

fn bluetooth_actions<'a>(q: &Quick) -> Vec<Element<'a, Message>> {
    let scanning = q.bt.adapter().is_some_and(|a| a.discovering);
    vec![
        InkButton::new(if scanning { "scanning" } else { "scan" })
            .flat()
            .on_press(Message::BtScan)
            .into(),
        InkButton::new("settings")
            .flat()
            .on_press(Message::Settings("bluetooth"))
            .into(),
    ]
}

fn bluetooth<'a>(q: &'a Quick) -> Element<'a, Message> {
    let mut rows: Vec<Element<'a, Message>> = Vec::new();
    for d in q.bt.friendly() {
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
        let name = if !d.name.is_empty() {
            d.name.clone()
        } else if !d.address.is_empty() {
            d.address.clone()
        } else {
            "unknown device".into()
        };
        let mut r = ListRow::new(name)
            .meta(meta.join(" · "))
            .selected(connected)
            .label_ink(if connected { Ink::Foam } else { Ink::Text })
            .disabled(d.busy)
            .on_press(Message::BtTap(d.path.clone()));
        if d.paired {
            r = r.push(
                InkButton::new("forget")
                    .ink(Ink::Love)
                    .flat()
                    .on_press(Message::BtForget(d.path.clone())),
            );
        }
        rows.push(r.into());
    }
    if rows.is_empty() {
        rows.push(empty(if q.bt.available() {
            "Nothing nearby is listening yet."
        } else {
            "This machine has no bluetooth adapter."
        }));
    }
    scrolled(rows)
}

// ── vpn ─────────────────────────────────────────────────────────────────────────────────

fn vpn<'a>(q: &'a Quick) -> Element<'a, Message> {
    let mut rows: Vec<Element<'a, Message>> = Vec::new();
    // Tailscale first, beside NetworkManager's (Ley's VPN page has the rest of it)
    if super::toggles::tailscale_present(&q.ts) {
        let ts = &q.ts;
        let on = ts.connected();
        let meta = match &ts.backend {
            Backend::Running => {
                let exit = ts
                    .exit_node_peer()
                    .map(|p| format!(" · exit {}", p.name))
                    .unwrap_or_default();
                format!(
                    "connected · {}{exit}",
                    if ts.tailnet.is_empty() {
                        "tailnet"
                    } else {
                        &ts.tailnet
                    }
                )
            }
            Backend::NeedsLogin | Backend::NeedsMachineAuth => "needs a login · settings".into(),
            Backend::Starting => "starting…".into(),
            _ => "tailscale".into(),
        };
        rows.push(
            ListRow::new("tailscale")
                .meta(meta)
                .selected(on)
                .label_ink(if on { Ink::Foam } else { Ink::Text })
                .disabled(!ts.can_change || ts.busy)
                .on_press(Message::TsTap)
                .into(),
        );
    }
    for p in &q.vpn.profiles {
        let active = q.vpn.active.contains(&p.uuid);
        let confirming = q.vpn_confirm == p.uuid;
        let meta = format!(
            "{}{}",
            if active { "connected · " } else { "" },
            if p.wireguard { "wireguard" } else { "openvpn" }
        );
        rows.push(
            ListRow::new(p.name.clone())
                .meta(meta)
                .selected(active)
                .label_ink(if active { Ink::Foam } else { Ink::Text })
                .disabled(q.vpn.busy)
                .on_press(Message::VpnTap(p.uuid.clone()))
                .push(
                    InkButton::new(if confirming { "delete?" } else { "delete" })
                        .ink(Ink::Love)
                        .flat()
                        .on_press(Message::VpnDelete(p.uuid.clone())),
                )
                .into(),
        );
    }
    if rows.is_empty() {
        rows.push(empty("No VPN profiles yet. Import a WireGuard or OpenVPN file."));
    }
    if q.vpn.busy {
        rows.push(caption("pick a file…").ink(Ink::Muted).into());
    }
    scrolled(rows)
}

// ── night light ─────────────────────────────────────────────────────────────────────────

fn night_light<'a>(q: &'a Quick, ctx: &Ctx) -> Element<'a, Message> {
    let night = &ctx.config.light.night;
    let warmth = match q.drag {
        Some((Knob::Warmth, v)) => v,
        _ => night.color_temperature as f32,
    };
    let dim = match q.drag {
        Some((Knob::Dim, v)) => v,
        _ => q.gamma as f32,
    };
    let setting =
        |name: &'static str, description: String, on: bool, message: Message| -> Element<'a, Message> {
            haiiro_iced::SettingRow::new(name)
                .description(description)
                .control(
                    haiiro_iced::Toggle::new(on)
                        .words("on", "off")
                        .on_toggle(move |_| message.clone()),
                )
                .into()
        };
    let knob = |name: &'static str, shown: String, slider: Slider<'a, Message>| -> Element<'a, Message> {
        column![
            hr(),
            row![
                text(Role::Body, name).width(Length::Fill),
                text(Role::Code, shown).ink(Ink::InkMuted),
            ],
            slider,
        ]
        .spacing(4)
        .into()
    };
    column![
        setting(
            "night light",
            if q.night {
                format!("Warm screen, {}K.", night.color_temperature)
            } else {
                "Off.".into()
            },
            q.night,
            Message::NightToggle,
        ),
        setting(
            "automatic",
            if q.night_times.by_sun {
                format!(
                    "From sunset {} to sunrise {}.",
                    q.night_times.from, q.night_times.to
                )
            } else {
                format!("From {} to {}.", night.from, night.to)
            },
            night.automatic,
            Message::NightAuto,
        ),
        // lower Kelvin is warmer: the track runs from cool to warm
        knob(
            "warmth",
            format!("{}K", (warmth / 100.).round() as i64 * 100),
            Slider::new(1200.0..=6500.0, 7700. - warmth, |v| Message::Slide(
                Knob::Warmth,
                7700. - v
            ))
            .step(100.)
            .on_release(Message::SlideEnd),
        ),
        knob(
            "dim",
            format!("{}%", dim.round() as i64),
            Slider::new(25.0..=100.0, dim, |v| Message::Slide(Knob::Dim, v))
                .step(5.)
                .on_release(Message::SlideEnd),
        ),
    ]
    .spacing(8)
    .height(Length::Fill)
    .into()
}

// ── output and input ────────────────────────────────────────────────────────────────────

fn audio_list<'a>(q: &'a Quick, kind: ListKind) -> Element<'a, Message> {
    let sink = kind == ListKind::Sink;
    let (nodes, current, streams) = if sink {
        (&q.audio.sinks, &q.audio.default_sink, &q.audio.sink_inputs)
    } else {
        (&q.audio.sources, &q.audio.default_source, &q.audio.source_outputs)
    };
    let mut rows: Vec<Element<'a, Message>> =
        vec![label(if sink { "devices" } else { "microphones" }).into()];
    for n in nodes {
        let meta = if n.mute {
            "muted".to_owned()
        } else {
            format!("{}%", (n.volume * 100.).round() as i64)
        };
        rows.push(
            ListRow::new(n.description.to_lowercase())
                .meta(meta)
                .selected(&n.name == current)
                .on_press(Message::SetDefault(kind, n.name.clone()))
                .into(),
        );
    }
    rows.push(hr());
    rows.push(label("apps").into());
    if streams.is_empty() {
        rows.push(
            body(if sink {
                "Nothing is playing."
            } else {
                "Nothing is listening."
            })
            .ink(Ink::Rose)
            .into(),
        );
    }
    for s in streams {
        let name = if s.media_name.is_empty() {
            s.app_name.to_lowercase()
        } else {
            format!("{} · {}", s.app_name, s.media_name).to_lowercase()
        };
        let knob = if sink {
            Knob::SinkApp(s.index)
        } else {
            Knob::SourceApp(s.index)
        };
        let shown = match q.drag {
            Some((k, v)) if k == knob => v,
            _ => (s.volume * 100.) as f32,
        };
        rows.push(
            column![
                row![
                    text(Role::Code, name)
                        .ink(if s.mute { Ink::Muted } else { Ink::Text })
                        .truncate()
                        .width(Length::Fill),
                    InkButton::new(if s.mute { "unmute" } else { "mute" })
                        .flat()
                        .on(s.mute)
                        .on_press(Message::AppMute(kind, s.index, !s.mute)),
                ]
                .align_y(Alignment::Center),
                Slider::new(0.0..=100.0, shown, move |v| Message::Slide(knob, v))
                    .step(1.)
                    .disabled(s.mute)
                    .on_release(Message::SlideEnd),
            ]
            .spacing(4)
            .into(),
        );
    }
    let _ = audio::HARD_MAX;
    scrolled(rows)
}
