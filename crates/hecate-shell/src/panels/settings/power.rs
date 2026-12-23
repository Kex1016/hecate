//! Settings › power: the power profile, what the power button and the lid do, dimming before
//! the screens lock or turn off, and the battery's charge limit.
//!
//! The lid and the charge limit are only shown on a machine that has them. The button and the
//! lid are carried out by [`buttons`], the dimming by the idle service, and the profile and the
//! limit belong to the machine's own daemons, reached through the [`UPower`] service.

use std::sync::Arc;

use haiiro_iced::{Ink, iced};
use iced::{Subscription, Task};
use serde_json::json;

use super::Settings;
use super::items::{Column, Control, Entry, Op, Setting, fmt_num};
use super::model::{Body, CONFIG_NOTE, Group, Num, Page};
use super::slot::{Slot, SlotId, Use};
use crate::config::schema::section;
use crate::core::panel::Ctx;
use crate::services::hub::Handle;
use crate::services::login::{self, buttons};
use crate::services::upower::{self, Command, Problem, UPower};

section! {
    /// The shell's own settings for this page (`power`).
    pub struct Power {
        /// What the power button does: `system` (what logind is set to), `menu` (the session
        /// menu), `sleep` or `nothing`.
        button: String = "system".to_owned(),
        /// What closing the lid does with no other monitor connected: `system`, `lock` or
        /// `nothing`.
        lid: String = "system".to_owned(),
        /// Seconds the screens dim before they lock or turn off (0 = never).
        dim: i64 = 10,
    }
}

pub const PAGE: Page = Page {
    id: "power",
    group: Group::Shell,
    keywords: "battery profile button lid dim charge",
    note: CONFIG_NOTE,
    body: Body::Slot(SlotId::Power),
    hidden: false,
};

const DIM: Num = Num::new(0.0, 30.0).step(5.0).unit("s").zero("never");

const BUTTON: [&str; 4] = ["system", "menu", "sleep", "nothing"];
const LID: [&str; 3] = ["system", "lock", "nothing"];

/// The keys of this page's own rows.
const PROFILE: &str = "profile";
const LIMIT: &str = "limit";

#[derive(Default)]
pub struct State {
    power: Arc<upower::State>,
    held: buttons::Held,
    /// logind's own words for the button and the lid.
    system: System,
}

#[derive(Debug, Clone, Default)]
pub struct System {
    button: Option<String>,
    lid: Option<String>,
}

#[derive(Debug, Clone)]
pub enum Msg {
    Power(Arc<upower::State>),
    Held(buttons::Held),
    System(System),
}

/// logind.conf's word for an action, as a person says it.
fn spoken(action: &str) -> &str {
    match action {
        "poweroff" => "shut down",
        "suspend" => "sleep",
        "ignore" => "do nothing",
        "halt" => "halt",
        "kexec" => "restart quickly",
        "suspend-then-hibernate" => "sleep, then hibernate",
        "hybrid-sleep" => "sleep and hibernate",
        "factory-reset" => "reset the machine",
        other => other,
    }
}

/// `system: …`, with what it is when logind says.
fn system_words(now: Option<&str>) -> String {
    match now {
        Some(action) => format!("system is what logind is set to, now: {}.", spoken(action)),
        None => "system is what logind is set to.".into(),
    }
}

fn profile_label(id: &str) -> &str {
    match id {
        "power-saver" => "saver",
        "performance" => "performance",
        other => other,
    }
}

fn degraded_words(why: &str) -> String {
    match why {
        "lap-detected" => "Performance is held back: the machine is on a lap.".into(),
        "high-operating-temperature" => "Performance is held back: the machine is hot.".into(),
        other => format!("Performance is held back: {other}."),
    }
}

/// A row that picks one of a config key's words.
fn choice(settings: &Settings, key: &str, name: &str, words: &[&str]) -> Setting {
    let now = settings.get(key);
    // an unknown word acts as `system`, the first
    let selected = words.iter().position(|w| now.as_str() == Some(*w)).unwrap_or(0);
    let mut s = Setting::new(
        format!("cfg:{key}"),
        name,
        Control::Segments {
            labels: words.iter().map(|w| (*w).to_owned()).collect(),
            selected,
        },
        Op::Cfg(key.to_owned()),
    );
    s.values = words.iter().map(|w| json!(w)).collect();
    s
}

impl State {
    fn profile_row(&self) -> Entry {
        let Some(p) = self.power.profiles.as_ref().filter(|p| !p.offered.is_empty()) else {
            return Entry::Note {
                text: "power-profiles-daemon isn't running, so there are no profiles to pick from.".into(),
                ink: Ink::Subtle,
                code: false,
            };
        };
        let mut s = Setting::new(
            "own:power:profile".into(),
            "profile",
            Control::Segments {
                labels: p.offered.iter().map(|o| profile_label(o).to_owned()).collect(),
                selected: p.offered.iter().position(|o| *o == p.active).unwrap_or(0),
            },
            Op::Slot(PROFILE.into()),
        );
        if let Some(Problem::Profile(why)) = &self.power.problem {
            s.desc = format!("Not changed: {why}");
            s.desc_ink = Ink::Love;
        } else if !p.degraded.is_empty() {
            s.desc = degraded_words(&p.degraded);
            s.desc_ink = Ink::Gold;
        } else {
            s.desc = "The same profiles as the battery window's. Kept over a restart.".into();
        }
        Entry::Setting(Box::new(s))
    }

    fn button_row(&self, settings: &Settings) -> Entry {
        let mut s = choice(settings, "power.button", "pressing it", &BUTTON);
        let own = !matches!(s.ctl, Control::Segments { selected: 0, .. });
        if own && !self.held.button {
            s.desc = "Not in effect: hecate has no XF86PowerOff bind for the shell, so the system still \
                      handles the button."
                .into();
            s.desc_ink = Ink::Gold;
        } else {
            s.desc = format!(
                "menu is the session menu; it doesn't open over the lock screen. {}",
                system_words(self.system.button.as_deref())
            );
        }
        Entry::Setting(Box::new(s))
    }

    fn lid_row(&self, settings: &Settings) -> Entry {
        let mut s = choice(settings, "power.lid", "closing it", &LID);
        s.desc = format!(
            "lock also turns the screen off. With another monitor connected, lock does nothing. {}",
            system_words(self.system.lid.as_deref())
        );
        Entry::Setting(Box::new(s))
    }

    fn dim_row(&self, settings: &Settings) -> Entry {
        let now = settings.get("power.dim").as_f64().unwrap_or(0.0);
        let mut s = Setting::new(
            "cfg:power.dim".into(),
            "dim beforehand",
            Control::Spin {
                text: if now <= 0.0 {
                    DIM.zero.to_owned()
                } else {
                    format!("{}{}", fmt_num(now), DIM.suffix)
                },
            },
            Op::Cfg("power.dim".into()),
        );
        s.range = Some((DIM.from, DIM.to, DIM.step));
        s.num = Some(DIM);
        s.desc = "A warning before the screens lock or turn off, whichever comes first. Any key or a move \
                  of the mouse takes it back."
            .into();
        Entry::Setting(Box::new(s))
    }

    fn limit_row(&self) -> Option<Entry> {
        let batteries: Vec<_> = self.power.limitable().collect();
        let first = batteries.first()?;
        let mut s = Setting::new(
            "own:power:limit".into(),
            "stop charging early",
            Control::Toggle {
                on: batteries.iter().all(|b| b.limit_enabled),
                on_text: "on".into(),
                off_text: "off".into(),
            },
            Op::Slot(LIMIT.into()),
        );
        if let Some(Problem::ChargeLimit(why)) = &self.power.problem {
            s.desc = format!("Not changed: {why}");
            s.desc_ink = Ink::Love;
        } else {
            let end = match first.limit_end {
                0 => "Stops below full".to_owned(),
                n => format!("Stops at {n}%"),
            };
            s.desc = format!("{end}, which keeps a battery that is always plugged in healthy for longer.");
        }
        Some(Entry::Setting(Box::new(s)))
    }
}

impl Slot for State {
    type Msg = Msg;

    const ENTRIES: &'static [(&'static str, &'static str, &'static str)] = &[
        ("performance", "profile", "saver, balanced, performance"),
        ("power button", "pressing it", "session menu, sleep, nothing"),
        (
            "screen",
            "dim beforehand",
            "A warning before the screens lock or turn off.",
        ),
    ];

    fn meta(&self, _settings: &Settings) -> Option<String> {
        Some(
            self.power
                .profiles
                .as_ref()
                .map(|p| profile_label(&p.active).to_owned())
                .unwrap_or_default(),
        )
    }

    fn columns(&self, settings: &Settings) -> Vec<Column> {
        let section = |name: &str| Entry::Section(name.to_owned());
        let mut left = vec![
            section("performance"),
            self.profile_row(),
            section("power button"),
            self.button_row(settings),
        ];
        if self.power.lid_present {
            left.extend([section("lid"), self.lid_row(settings)]);
        }
        let mut right = vec![section("screen"), self.dim_row(settings)];
        if let Some(row) = self.limit_row() {
            right.extend([section("battery"), row]);
        }
        vec![left, right]
    }

    fn used(&mut self, _settings: &mut Settings, key: &str, what: Use, _ctx: &Ctx) -> Task<Msg> {
        let command = match (key, what) {
            (PROFILE, Use::Pick(i)) => {
                let Some(p) = &self.power.profiles else {
                    return Task::none();
                };
                match p.offered.get(i) {
                    Some(id) if *id != p.active => Command::SetProfile(id.clone()),
                    _ => return Task::none(),
                }
            }
            (LIMIT, Use::Toggle(on)) => Command::ChargeLimit(on),
            _ => return Task::none(),
        };
        Handle::<UPower>::get().send(command);
        Task::none()
    }

    fn update(&mut self, _settings: &mut Settings, msg: Msg, _ctx: &Ctx) -> Task<Msg> {
        match msg {
            Msg::Power(p) => self.power = p,
            Msg::Held(h) => self.held = h,
            Msg::System(s) => self.system = s,
        }
        Task::none()
    }

    fn shown(&mut self, _settings: &mut Settings, _ctx: &Ctx) -> Task<Msg> {
        let read = crate::services::hub::runtime().spawn(async {
            System {
                button: login::handles("HandlePowerKey").await,
                lid: login::handles("HandleLidSwitch").await,
            }
        });
        Task::perform(read, |s| Msg::System(s.unwrap_or_default()))
    }

    fn subscription(&self, ctx: &Ctx) -> Subscription<Msg> {
        Subscription::batch([
            crate::services::watch::<UPower>(ctx).map(Msg::Power),
            Subscription::run(buttons::held).map(Msg::Held),
        ])
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::services::upower::{Device, Kind, Profiles};

    fn rows(state: &State, settings: &Settings) -> Vec<Setting> {
        state
            .columns(settings)
            .into_iter()
            .flatten()
            .filter_map(|e| match e {
                Entry::Setting(s) => Some(*s),
                _ => None,
            })
            .collect()
    }

    fn row(state: &State, settings: &Settings, name: &str) -> Option<Setting> {
        rows(state, settings).into_iter().find(|s| s.name == name)
    }

    fn laptop() -> upower::State {
        upower::State {
            lid_present: true,
            profiles: Some(Profiles {
                active: "balanced".into(),
                offered: vec!["power-saver".into(), "balanced".into(), "performance".into()],
                degraded: String::new(),
            }),
            devices: vec![Device {
                kind: Kind::Battery,
                power_supply: true,
                limit_supported: true,
                limit_end: 80,
                ..Device::default()
            }],
            ..upower::State::default()
        }
    }

    #[test]
    fn a_desktop_has_no_lid_and_no_charge_limit() {
        let settings = Settings::default();
        let names: Vec<String> = rows(&State::default(), &settings)
            .into_iter()
            .map(|s| s.name)
            .collect();
        assert_eq!(names, ["pressing it", "dim beforehand"]);
        // a mouse's battery is not the machine's
        let mut power = laptop();
        power.lid_present = false;
        power.devices[0].power_supply = false;
        let state = State {
            power: Arc::new(power),
            ..State::default()
        };
        assert!(row(&state, &settings, "stop charging early").is_none());
        assert!(row(&state, &settings, "closing it").is_none());
    }

    #[test]
    fn a_laptop_shows_what_it_has() {
        let settings = Settings::default();
        let mut state = State {
            power: Arc::new(laptop()),
            system: System {
                button: Some("poweroff".into()),
                lid: Some("suspend".into()),
            },
            ..State::default()
        };
        let profile = row(&state, &settings, "profile").unwrap();
        assert_eq!(
            profile.ctl,
            Control::Segments {
                labels: vec!["saver".into(), "balanced".into(), "performance".into()],
                selected: 1
            }
        );
        let limit = row(&state, &settings, "stop charging early").unwrap();
        assert!(limit.desc.starts_with("Stops at 80%"), "{}", limit.desc);
        assert!(
            row(&state, &settings, "closing it")
                .unwrap()
                .desc
                .ends_with("now: sleep.")
        );
        assert!(
            row(&state, &settings, "pressing it")
                .unwrap()
                .desc
                .ends_with("now: shut down.")
        );

        let mut refused = laptop();
        refused.problem = Some(Problem::ChargeLimit("not allowed".into()));
        state.power = Arc::new(refused);
        let limit = row(&state, &settings, "stop charging early").unwrap();
        assert_eq!(
            (limit.desc.as_str(), limit.desc_ink),
            ("Not changed: not allowed", Ink::Love)
        );
        assert_ne!(row(&state, &settings, "profile").unwrap().desc_ink, Ink::Love);
    }

    #[test]
    fn says_when_the_system_still_has_the_button() {
        let mut settings = Settings::default();
        let mut state = State::default();
        let desc = |s: &State, settings: &Settings| row(s, settings, "pressing it").unwrap().desc;
        assert!(!desc(&state, &settings).starts_with("Not in effect"));
        settings.shadow.insert("power.button".into(), json!("sleep"));
        assert!(desc(&state, &settings).starts_with("Not in effect"));
        state.held.button = true;
        assert!(!desc(&state, &settings).starts_with("Not in effect"));
    }
}
