//! Tests of the settings panel: that the pages are the old QML app's (names and keys, frozen), that every key
//! exists, and that what the panel writes lands in the same files as before.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
use std::sync::Arc;

use iced::keyboard::{self, Key, key::Named};
use serde_json::{Value, json};

use super::items::Control;
use super::slot::Slot;
use super::*;
use crate::config::Config;
use crate::core::panel::{Ctx, Panel};

fn ctx() -> Ctx {
    Ctx::new(Arc::new(Config::default()))
}

/// The rows (`name`, `key`) of one page of the QML settings app, frozen when that app was
/// deleted (`fixtures/qml-rows.tsv`: page file stem, name, key).
fn qml_rows(stem: &str) -> BTreeSet<(String, String)> {
    include_str!("fixtures/qml-rows.tsv")
        .lines()
        .filter(|l| !l.starts_with('#'))
        .filter_map(|l| {
            let mut c = l.split('\t');
            let (s, n, k) = (c.next()?, c.next()?, c.next()?);
            (s == stem).then(|| (n.to_owned(), k.to_owned()))
        })
        .collect()
}

fn file_of(id: &str) -> String {
    let mut words = id.split(' ').map(|w| {
        let mut c = w.chars();
        c.next()
            .map(|f| f.to_uppercase().collect::<String>() + c.as_str())
            .unwrap_or_default()
    });
    words.by_ref().collect::<String>()
}

fn src_key(r: &model::Row) -> Option<&'static str> {
    match r.src {
        model::Src::Config(k) | model::Src::Hecate(k, _) => Some(k),
        model::Src::Own => None,
    }
}

/// QML rows the port dropped on purpose: nothing read their key, or what they set is gone, or
/// they moved to a page of their own.
/// (page, name, key), as in the fixture.
const DROPPED: &[(&str, &str, &str)] = &[
    ("Bar", "hide when not in use", "bar.autoHide.enable"),
    (
        "Bar",
        "show while holding super",
        "bar.autoHide.showWhenPressingSuper.enable",
    ),
    ("Desktop", "corner", "background.clock.corner"),
    ("Desktop", "show notifications", "lock.notifications"),
    (
        "Desktop",
        "silent in fullscreen",
        "notifications.silentInFullscreen",
    ),
    ("Desktop", "sounds", "notifications.sounds"),
    ("Desktop", "style", "background.clock.style"),
    ("Desktop", "toast timeout", "notifications.timeout"),
    ("General", "battery sounds", "sounds.battery"),
    // on the page you
    ("General", "name", "profile.displayName"),
    ("General", "loudest", "audio.protection.maxAllowed"),
    ("General", "volume protection", "audio.protection.enable"),
    ("LoginScreen", "status line", "greeter.showStatusText"),
    ("LoginScreen", "status text", "greeter.statusText"),
    ("Panels", "sloppy matching", "search.sloppy"),
    (
        "Services",
        "stop other notification daemons",
        "conflictKiller.autoKillNotificationDaemons",
    ),
    ("Services", "stop other trays", "conflictKiller.autoKillTrays"),
    ("Services", "use my location", "bar.weather.enableGPS"),
];

/// Every QML row is still on its page, but for the dropped ones. A page may have more rows.
#[test]
fn pages_keep_the_qml_names_and_keys() {
    let mut dropped = 0;
    for page in model::PAGES {
        if !matches!(page.body, model::Body::Columns(_)) {
            continue;
        }
        let stem = file_of(page.id);
        let ours: BTreeSet<(String, String)> = model::rows_of(page)
            .into_iter()
            .filter_map(|(_, r)| src_key(&r).map(|k| (r.name.to_owned(), k.to_owned())))
            .collect();
        let gone: BTreeSet<(String, String)> = DROPPED
            .iter()
            .filter(|(s, ..)| *s == stem)
            .map(|(_, n, k)| ((*n).to_owned(), (*k).to_owned()))
            .collect();
        let theirs = qml_rows(&stem);
        assert!(
            gone.is_subset(&theirs),
            "page {}: DROPPED lists a row the QML never had",
            page.id
        );
        assert!(
            gone.is_disjoint(&ours),
            "page {}: a dropped row is back, take it off DROPPED",
            page.id
        );
        let missing: Vec<_> = theirs.difference(&ours).filter(|r| !gone.contains(*r)).collect();
        assert!(
            missing.is_empty(),
            "page {}: missing from the port {missing:?}",
            page.id
        );
        dropped += gone.len();
    }
    assert_eq!(dropped, DROPPED.len(), "a DROPPED row names no page");
}

fn defaults() -> Value {
    serde_json::to_value(Config::default()).unwrap()
}

/// What a row's control can show of a value.
fn fits(kind: model::Kind, v: &Value) -> Result<(), String> {
    use model::{Kind, Values};
    let ok = match kind {
        Kind::Toggle { .. } => v.is_boolean(),
        Kind::Choice { values, labels } => {
            if values.len() != labels.len() {
                return Err(format!("{} values, {} labels", values.len(), labels.len()));
            }
            match values {
                Values::Str(all) => v.as_str().is_some_and(|s| all.contains(&s)),
                Values::Bool => v.is_boolean(),
            }
        }
        Kind::Number(n) => v.as_f64().is_some_and(|f| {
            let shown = f / n.divisor;
            (n.from..=n.to).contains(&shown)
        }),
        Kind::Text { .. } => v.is_string(),
        _ => true,
    };
    if ok {
        Ok(())
    } else {
        Err(format!("{v} does not fit {kind:?}"))
    }
}

/// Types, ranges and choices: what a row shows when nothing was set is something it can set.
#[test]
fn every_row_can_show_its_default() {
    use model::{Src, When};
    let defaults = defaults();
    let mut wrong = Vec::new();
    for page in model::PAGES {
        for (_, r) in model::rows_of(page) {
            let shown = match r.src {
                Src::Config(k) => hecate::lookup(&defaults, k).cloned(),
                Src::Hecate(_, fb) => Some(fb.value()),
                Src::Own => None,
            };
            if let Some(v) = shown
                && let Err(e) = fits(r.kind, &v)
            {
                wrong.push(format!("{} / {}: {e}", page.id, r.name));
            }
            for w in r.when {
                let ok = match *w {
                    When::On(k) | When::Off(k) => hecate::lookup(&defaults, k).is_some_and(Value::is_boolean),
                    When::Is(k, _) | When::Not(k, _) => {
                        hecate::lookup(&defaults, k).is_some_and(Value::is_string)
                    }
                    When::Cakeos | When::AppleId => true,
                };
                if !ok {
                    wrong.push(format!("{} / {}: {w:?} names no such key", page.id, r.name));
                }
            }
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// The keys no row literal holds: those built at run time (the gamepad and recording pages),
/// and those a page writes by itself (aliases, the widgets' monitor, the calendar for events).
#[test]
fn every_key_a_page_writes_has_a_default() {
    let defaults = defaults();
    let ctx = ctx();
    let mut p = Settings::new(ctx.config.clone());
    let _ = p.set_open(true, &ctx);
    let mut built = 0;
    // hecate's keys can start like a section of the shell's
    let mut compositor = BTreeSet::new();
    for page in model::PAGES {
        for s in items::walk(&p.columns_of(page)) {
            compositor.extend(s.id.strip_prefix("hecate:").map(str::to_owned));
            if let items::Op::Cfg(k) = &s.op {
                assert!(
                    hecate::lookup(&defaults, k).is_some(),
                    "{} / {}: no default for {k}",
                    page.id,
                    s.name
                );
                built += 1;
            }
        }
    }
    assert!(built > 50, "the pages were built: {built}");
    let sections = defaults.as_object().unwrap();
    for (file, text) in sources(&Path::new(env!("CARGO_MANIFEST_DIR")).join("src/panels/settings")) {
        for literal in text.split('"').skip(1).step_by(2) {
            let mut parts = literal.split('.');
            let head = parts.next().unwrap_or_default();
            let rest: Vec<_> = parts.collect();
            let is_key = !rest.is_empty()
                && rest.iter().all(|w| !w.is_empty() && w.chars().all(|c| c.is_ascii_alphanumeric()))
                // a section with no keys of its own (`keyboard`) only names hecate's
                && sections
                    .get(head)
                    .and_then(Value::as_object)
                    .is_some_and(|o| !o.is_empty())
                && !compositor.contains(literal)
                // `calendars.toml` and `keyboard.rs` are files
                && !matches!(rest.last(), Some(&("toml" | "json" | "rs")))
                // a NixOS option the region page names
                && literal != "time.timeZone";
            if is_key {
                assert!(
                    hecate::lookup(&defaults, literal).is_some(),
                    "{file}: no default for {literal}"
                );
            }
        }
    }
}

/// The Rust files under `dir` but for tests, each without its comments and test modules.
fn sources(dir: &Path) -> Vec<(String, String)> {
    let mut out = Vec::new();
    for entry in std::fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        let name = path.file_name().unwrap().to_string_lossy().into_owned();
        if path.is_dir() {
            if name != "testing" && name != "tests" {
                out.extend(sources(&path));
            }
        } else if name.ends_with(".rs") && name != "tests.rs" {
            let text = std::fs::read_to_string(&path).unwrap();
            out.push((path.display().to_string(), code_of(&text)));
        }
    }
    out
}

fn code_of(text: &str) -> String {
    let mut out = String::new();
    let mut lines = text.lines().peekable();
    while let Some(line) = lines.next() {
        // `#[cfg(test)] mod x {` up to its closing brace; a `mod tests;` is another file
        if line == "#[cfg(test)]"
            && lines
                .peek()
                .is_some_and(|l| l.starts_with("mod ") && l.ends_with('{'))
        {
            for line in lines.by_ref() {
                if line == "}" {
                    break;
                }
            }
        } else if !line.trim_start().starts_with("//") {
            out.push_str(line);
            out.push('\n');
        }
    }
    out
}

/// The name of a config field in Rust: `enableGPS` is `enable_gps`.
fn snake(word: &str) -> String {
    let mut out = String::new();
    let mut lower = false;
    for c in word.chars() {
        if c.is_ascii_uppercase() && lower {
            out.push('_');
        }
        lower = c.is_ascii_lowercase() || c.is_ascii_digit();
        out.push(c.to_ascii_lowercase());
    }
    out
}

/// Whether `code` reads `key` by name: as the literal, or as `parent.field`, where the parent
/// is the section of that name or a local called after it.
fn reads(code: &str, key: &str) -> bool {
    let parts: Vec<String> = key.split('.').map(snake).collect();
    let (field, path) = parts.split_last().unwrap();
    let needle = format!("{}.{field}", path.last().unwrap());
    code.contains(&format!("\"{key}\"")) || has(code, &needle)
}

/// `needle` in `code` as whole names: not the tail or the start of a longer one.
fn has(code: &str, needle: &str) -> bool {
    let word = |c: char| c.is_ascii_alphanumeric() || c == '_';
    code.match_indices(needle).any(|(i, _)| {
        (!needle.starts_with(word) || !code[..i].ends_with(word))
            && !code[i + needle.len()..].starts_with(word)
    })
}

/// Reads through a local name or a struct passed on: (key, file, the expression in it).
const INDIRECT: &[(&str, &str, &str)] = &[
    (
        "background.widgets.screens",
        "panels/widgets/state.rs",
        "w.screens",
    ),
    (
        "bar.resources.cpuWarningThreshold",
        "panels/bar/mod.rs",
        "warn.cpu_warning_threshold",
    ),
    (
        "bar.resources.memoryWarningThreshold",
        "panels/bar/mod.rs",
        "warn.memory_warning_threshold",
    ),
    (
        "bar.resources.swapWarningThreshold",
        "panels/bar/mod.rs",
        "warn.swap_warning_threshold",
    ),
    ("bar.weather.useUSCS", "panels/widgets/mod.rs", "w.use_uscs"),
    (
        "battery.automaticSuspend",
        "services/upower.rs",
        "c.automatic_suspend",
    ),
    ("battery.critical", "services/upower.rs", "c.critical"),
    (
        "regionSelector.targetRegions.windows",
        "panels/region/mod.rs",
        "cfg.windows",
    ),
    (
        "screenRecord.clipsPath",
        "services/recorder/options.rs",
        "cfg.clips_path",
    ),
    ("screenRecord.codec", "services/recorder/options.rs", "cfg.codec"),
    (
        "screenRecord.container",
        "services/recorder/options.rs",
        "cfg.container",
    ),
    (
        "screenRecord.frameRate",
        "services/recorder/options.rs",
        "cfg.frame_rate",
    ),
    (
        "screenRecord.pointer",
        "services/recorder/options.rs",
        "cfg.pointer",
    ),
    (
        "screenRecord.quality",
        "services/recorder/options.rs",
        "cfg.quality",
    ),
    (
        "screenRecord.savePath",
        "services/recorder/options.rs",
        "cfg.save_path",
    ),
    ("tray.filterPassive", "services/tray/mod.rs", "c.filter_passive"),
    (
        "schedule.allDayAt",
        "services/schedule/reminders.rs",
        "cfg.all_day_at",
    ),
    (
        "schedule.calendarLeads",
        "services/schedule/reminders.rs",
        "cfg.calendar_leads",
    ),
    (
        "schedule.eventAlarms",
        "services/schedule/reminders.rs",
        "cfg.event_alarms",
    ),
    (
        "schedule.reminderSnooze",
        "services/schedule/engine.rs",
        "cfg.reminder_snooze",
    ),
    (
        "schedule.reminderSound",
        "services/schedule/mod.rs",
        "cfg.reminder_sound",
    ),
    (
        "schedule.ringMinutes",
        "services/schedule/engine.rs",
        "cfg.ring_minutes",
    ),
    (
        "schedule.throughDnd",
        "services/schedule/mod.rs",
        "cfg.through_dnd",
    ),
];

/// Read by `hecate-greetd sync` from the shell's config file, in its own repository.
const READ_BY_GREETD: &[&str] = &[
    "greeter.displays",
    "greeter.input",
    "greeter.listUsers",
    "greeter.screenOff",
    "greeter.share",
];

/// Read by the kit (crates/haiiro-iced/src/access.rs), which every haiiro app shares.
const READ_BY_KIT: &[&str] = &["accessibility.strongerContrast", "accessibility.textSize"];

/// A row nothing reads does nothing. (The compositor's rows are read by the compositor.)
#[test]
fn every_rows_key_is_read_outside_the_config_and_the_settings() {
    let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let code: BTreeMap<String, String> = sources(&src)
        .into_iter()
        .map(|(file, text)| {
            let file = Path::new(&file).strip_prefix(&src).unwrap().display().to_string();
            // one line, with `a\n    .b` as `a.b`
            (
                file,
                text.split_whitespace()
                    .collect::<Vec<_>>()
                    .join(" ")
                    .replace(" .", "."),
            )
        })
        .filter(|(file, _)| !file.starts_with("config/") && !file.starts_with("panels/settings/"))
        .collect();
    let mut keys = BTreeSet::new();
    let ctx = ctx();
    let mut p = Settings::new(ctx.config.clone());
    let _ = p.set_open(true, &ctx);
    for page in model::PAGES {
        for (_, r) in model::rows_of(page) {
            if let model::Src::Config(k) = r.src {
                keys.insert(k.to_owned());
            }
        }
        for s in items::walk(&p.columns_of(page)) {
            if let items::Op::Cfg(k) = &s.op {
                keys.insert(k.clone());
            }
        }
    }
    let unread: BTreeSet<&str> = keys
        .iter()
        .map(String::as_str)
        .filter(|k| !code.values().any(|text| reads(text, k)))
        .collect();
    let indirect: BTreeSet<&str> = INDIRECT.iter().map(|(k, ..)| *k).collect();
    for (key, file, expr) in INDIRECT {
        assert!(
            code.get(*file).is_some_and(|text| has(text, expr)),
            "{key}: {file} no longer has `{expr}`"
        );
    }
    let known: BTreeSet<&str> = READ_BY_GREETD
        .iter()
        .chain(READ_BY_KIT)
        .copied()
        .chain(indirect)
        .collect();
    let new: Vec<_> = unread.difference(&known).collect();
    let stale: Vec<_> = known.difference(&unread).collect();
    assert!(new.is_empty(), "rows nothing reads: {new:?}");
    assert!(
        stale.is_empty(),
        "read by name now, or no row: take off the list: {stale:?}"
    );
}

/// Stands in for the pages to come: the wiring a page of its own module gets is tested with it.
#[derive(Default)]
pub struct Probe {
    log: Vec<String>,
    on: bool,
    draws: bool,
}

#[derive(Debug, Clone)]
pub enum ProbeMsg {
    Click,
    Tick,
}

pub const PROBE: model::Page = model::Page {
    id: "probe",
    group: model::Group::Shell,
    keywords: "",
    note: "",
    body: model::Body::Slot(SlotId::Probe),
    hidden: false,
};

impl Slot for Probe {
    type Msg = ProbeMsg;

    fn columns(&self, _settings: &Settings) -> Vec<items::Column> {
        let row = |id: &str, ctl: Control| {
            let op = items::Op::Slot(id.to_owned());
            items::Entry::Setting(Box::new(items::Setting::new(format!("probe.{id}"), id, ctl, op)))
        };
        vec![vec![
            row(
                "toggle",
                Control::Toggle {
                    on: self.on,
                    on_text: "on".into(),
                    off_text: "off".into(),
                },
            ),
            row(
                "pick",
                Control::Segments {
                    labels: vec!["a".into(), "b".into()],
                    selected: 0,
                },
            ),
            row("spin", Control::Spin { text: "1".into() }),
            row(
                "buttons",
                Control::Buttons {
                    lead: None,
                    buttons: vec![items::btn("go", haiiro_iced::Ink::Foam)],
                },
            ),
            row(
                "text",
                Control::Text {
                    value: String::new(),
                    placeholder: String::new(),
                    columns: 8,
                    secret: false,
                    clear: false,
                },
            ),
        ]]
    }

    fn used(&mut self, _settings: &mut Settings, key: &str, what: Use, _ctx: &Ctx) -> Task<ProbeMsg> {
        if let Use::Toggle(on) = what {
            self.on = on;
        }
        self.log.push(format!("{key} {what:?}"));
        Task::none()
    }

    fn update(&mut self, _settings: &mut Settings, msg: ProbeMsg, _ctx: &Ctx) -> Task<ProbeMsg> {
        self.log.push(format!("{msg:?}"));
        Task::none()
    }

    fn from_pointer(msg: &ProbeMsg) -> bool {
        matches!(msg, ProbeMsg::Click)
    }

    fn draws(&self) -> bool {
        self.draws
    }

    fn key(
        &mut self,
        _settings: &mut Settings,
        key: &Key,
        _mods: keyboard::Modifiers,
        _captured: bool,
        _ctx: &Ctx,
    ) -> Keyed<ProbeMsg> {
        match key {
            Key::Named(Named::Escape) => Keyed::Back,
            Key::Named(Named::Tab) => Keyed::Pass,
            _ => {
                self.log.push("key".into());
                Keyed::Done(Task::none())
            }
        }
    }

    fn shown(&mut self, _settings: &mut Settings, _ctx: &Ctx) -> Task<ProbeMsg> {
        self.log.push("shown".into());
        Task::none()
    }

    fn hidden(&mut self, _settings: &mut Settings, _ctx: &Ctx) {
        self.log.push("hidden".into());
    }
}

/// A panel on the probe's page, as the rail would leave it.
fn on_probe(ctx: &Ctx) -> Settings {
    let mut p = Settings::new(ctx.config.clone());
    let _ = p.set_open(true, ctx);
    p.home = false;
    let _ = p.select(PROBE.id, ctx);
    p
}

#[test]
fn a_slot_pages_rows_reach_it() {
    let ctx = ctx();
    let mut p = on_probe(&ctx);
    assert_eq!(p.current_page().id, PROBE.id);
    let _ = p.enter_page(&ctx);
    assert_eq!((p.zone, p.cursor.as_str()), (Zone::Page, "probe.toggle"));
    let _ = p.toggle("probe.toggle", &ctx);
    let _ = p.pick("probe.pick", 1, &ctx);
    let _ = p.step("probe.spin", 0, -1, &ctx);
    let _ = p.step("probe.spin", 1, 1, &ctx);
    let _ = p.press("probe.buttons", 0, &ctx);
    // Enter sends a slot's text once: leaving the row afterwards sends nothing
    p.edit = Some(("probe.text".into(), "hello".into()));
    let _ = p.update(Message::Commit("probe.text".into()), &ctx);
    let _ = p.toggle("probe.toggle", &ctx);
    let _ = p.update(Message::Action(items::Op::Slot("link".into())), &ctx);
    let _ = p.update(Message::Slot(SlotMsg::Probe(ProbeMsg::Tick)), &ctx);
    assert_eq!(
        p.slots.probe.log,
        [
            "shown",
            "toggle Toggle(true)",
            "pick Pick(1)",
            "spin Step(-1, 0)",
            "spin Step(1, 1)",
            "buttons Press(0)",
            "text Text(\"hello\")",
            "toggle Toggle(false)",
            "link Press(0)",
            "Tick",
        ]
    );
    assert!(!p.slots.probe.on, "the state the page kept is still there");
}

/// Something done to a panel that takes it off the page it is on.
type Leave = fn(&mut Settings, &Ctx);

#[test]
fn a_slot_page_hears_once_when_it_leaves_the_screen() {
    let ctx = ctx();
    let leave: [(&str, Leave); 4] = [
        ("home", |p, ctx| {
            let _ = p.update(Message::Go(true), ctx);
        }),
        ("another page", |p, ctx| {
            let _ = p.update(Message::Select("bar".into()), ctx);
        }),
        ("search", |p, ctx| press(p, Key::Character("b".into()), ctx)),
        ("closed", |p, ctx| {
            let _ = p.shortcut("settingsToggle", true, ctx);
        }),
    ];
    for (how, leave) in leave {
        let mut p = on_probe(&ctx);
        let _ = p.update(Message::Slot(SlotMsg::Probe(ProbeMsg::Tick)), &ctx);
        assert!(!p.slots.probe.log.contains(&"hidden".to_owned()), "{how}");
        leave(&mut p, &ctx);
        let _ = p.update(Message::Slot(SlotMsg::Probe(ProbeMsg::Tick)), &ctx);
        let times = p.slots.probe.log.iter().filter(|l| *l == "hidden").count();
        assert_eq!(times, 1, "{how}");
    }
}

#[test]
fn a_page_that_draws_itself_gets_the_keys() {
    let ctx = ctx();
    let mut p = on_probe(&ctx);
    p.slots.probe.draws = true;
    p.slots.probe.log.clear();
    let _ = p.enter_page(&ctx);
    assert_eq!(p.zone, Zone::Page);
    press(&mut p, Key::Named(Named::ArrowDown), &ctx);
    assert_eq!(p.slots.probe.log, ["key"]);
    press(&mut p, Key::Named(Named::Escape), &ctx);
    assert_eq!(p.zone, Zone::Rail);
    // the mouse on the page takes the keys back to it; its other messages don't
    let _ = p.update(Message::Slot(SlotMsg::Probe(ProbeMsg::Tick)), &ctx);
    assert_eq!(p.zone, Zone::Rail);
    let _ = p.update(Message::Slot(SlotMsg::Probe(ProbeMsg::Click)), &ctx);
    assert_eq!(p.zone, Zone::Page);
}

#[test]
fn every_slot_has_one_page_and_an_unbuilt_page_is_nowhere() {
    for id in SlotId::ALL.iter().filter(|id| **id != SlotId::Probe) {
        let pages = model::PAGES
            .iter()
            .filter(|p| p.body == model::Body::Slot(*id))
            .count();
        // the mouse page is fixed rows until the pointer task takes its slot
        let fixed = *id == SlotId::Pointer && pages == 0;
        assert!(pages == 1 || fixed, "{id:?}: {pages} pages");
    }
    let ctx = ctx();
    let mut p = Settings::new(ctx.config.clone());
    for page in model::PAGES.iter().filter(|p| p.hidden) {
        assert!(model::page_by_id(page.id).is_none(), "{}", page.id);
        assert!(model::pages(true).iter().all(|p| p.id != page.id), "{}", page.id);
        let _ = p.open_page(page.id, &ctx);
        assert_ne!(p.current_page().id, page.id);
    }
}

#[test]
fn page_ids_are_unique_and_the_rail_hides_hecate_off_hecate() {
    let ids: BTreeSet<_> = model::PAGES.iter().map(|p| p.id).collect();
    assert_eq!(ids.len(), model::PAGES.len());
    assert!(
        model::pages(false)
            .iter()
            .all(|p| p.group != model::Group::Hecate)
    );
    assert!(model::pages(true).len() > model::pages(false).len());
}

fn group_lines(lines: &[model::Line]) -> Vec<(&'static str, bool, usize)> {
    lines
        .iter()
        .filter_map(|l| match l {
            model::Line::Group {
                name, open, pages, ..
            } => Some((*name, *open, *pages)),
            _ => None,
        })
        .collect()
}

fn page_lines(lines: &[model::Line]) -> Vec<&'static str> {
    lines
        .iter()
        .filter_map(|l| match l {
            model::Line::Page { id, .. } => Some(*id),
            _ => None,
        })
        .collect()
}

#[test]
fn every_page_has_one_place_in_the_rail() {
    let placed: Vec<&str> = model::RAIL.iter().flat_map(|(_, p)| p.iter().copied()).collect();
    for page in model::PAGES {
        let times = placed.iter().filter(|id| **id == page.id).count();
        let expected = usize::from(page.group != model::Group::End);
        assert_eq!(times, expected, "{}", page.id);
    }
    for id in &placed {
        assert!(model::PAGES.iter().any(|p| p.id == *id), "{id}");
    }
}

#[test]
fn only_the_group_of_the_current_page_is_open() {
    let lines = model::rail(true, "bar");
    let groups = group_lines(&lines);
    let names: Vec<&str> = groups.iter().map(|g| g.0).collect();
    assert_eq!(names, ["shell", "system", "input", "hecate"]);
    for (name, open, _) in &groups {
        assert_eq!(*open, *name == "shell", "{name}");
    }
    let shown = page_lines(&lines);
    assert!(shown.contains(&"general"));
    assert!(!shown.contains(&"wi-fi") && !shown.contains(&"windows"));
    assert_eq!(shown.last(), Some(&"about"));
}

#[test]
fn a_closed_group_counts_the_lines_it_opens_into() {
    for (name, ids) in model::RAIL {
        let Some(first) = ids.iter().find(|id| model::page_by_id(id).is_some()) else {
            continue;
        };
        let open = model::rail(true, first);
        let closed = model::rail(true, "about");
        let counted = group_lines(&closed).into_iter().find(|g| g.0 == name).unwrap().2;
        let entries = open
            .iter()
            .filter(|l| matches!(l, model::Line::Page { depth: 1, .. } | model::Line::Fold { .. }))
            .count();
        assert_eq!(counted, entries, "{name}");
    }
}

#[test]
fn every_page_can_be_reached_in_the_rail() {
    for hecate in [true, false] {
        for page in model::pages(hecate) {
            let lines = model::rail(hecate, page.id);
            assert!(page_lines(&lines).contains(&page.id), "{}", page.id);
        }
    }
}

#[test]
fn network_folds_into_one_line_until_you_are_in_it() {
    let closed = model::rail(true, "bluetooth");
    assert!(closed.iter().any(|l| matches!(
        l,
        model::Line::Fold {
            name: "network",
            open: false,
            first: "wi-fi"
        }
    )));
    assert!(!page_lines(&closed).contains(&"vpn"));
    let open = model::rail(true, "vpn");
    assert!(open.iter().any(|l| matches!(
        l,
        model::Line::Fold {
            name: "network",
            open: true,
            ..
        }
    )));
    for id in ["wi-fi", "ethernet", "vpn", "saved"] {
        assert!(open.contains(&model::Line::Page { id, depth: 2 }), "{id}");
    }
}

#[test]
fn a_group_never_holds_one_page_or_none() {
    for hecate in [true, false] {
        let groups = group_lines(&model::rail(hecate, "general"));
        assert!(groups.iter().all(|g| g.2 > 1), "{groups:?}");
    }
    // off hecate the gamepad is all there is of input: it stands where its group would
    let lines = model::rail(false, "general");
    assert!(lines.contains(&model::Line::Page {
        id: "gamepad",
        depth: 0
    }));
    assert!(group_lines(&lines).iter().all(|g| g.0 != "hecate"));
}

#[test]
fn the_arrows_step_through_the_pages_in_the_rails_order() {
    let order: Vec<&str> = model::RAIL.iter().flat_map(|(_, p)| p.iter().copied()).collect();
    let visible: Vec<&str> = model::pages(true).iter().map(|p| p.id).collect();
    let mut expected: Vec<&str> = order
        .into_iter()
        .filter(|id| model::page_by_id(id).is_some())
        .collect();
    expected.push("about");
    assert_eq!(visible, expected);
}

#[test]
fn moved_pages_still_open_by_name_and_search() {
    let ctx = ctx();
    for (id, group) in [
        ("displays", "system"),
        ("mouse", "input"),
        ("gamepad", "input"),
        ("shortcuts", "input"),
    ] {
        let mut p = Settings::new(ctx.config.clone());
        let _ = p.open_page(id, &ctx);
        p.is_hecate = true;
        assert_eq!(p.current_page().id, id);
        let open: Vec<&str> = group_lines(&model::rail(true, id))
            .into_iter()
            .filter(|g| g.1)
            .map(|g| g.0)
            .collect();
        assert_eq!(open, [group], "{id}");
        assert!(search::search(id, true, 40).iter().any(|h| h.page == id), "{id}");
    }
    // the rail's own words find the page too
    assert!(
        search::search("mouse and touchpad", true, 40)
            .iter()
            .any(|h| h.page == "mouse")
    );
}

#[test]
fn a_row_the_config_file_refuses_keeps_its_value_and_says_so() {
    let dir = std::env::temp_dir().join(format!("hecate-settings-unsaved-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("config.json");
    for broken in ["", "{ \"bar\": "] {
        std::fs::write(&path, broken).unwrap();
        let mut p = Settings::new(Arc::new(Config::default()));
        p.config_path = path.clone();
        let before = p.get("sound.step");
        p.write_cfg("sound.step", json!(9));
        assert_eq!(p.get("sound.step"), before, "{broken:?}");
        assert_eq!(p.pending.len(), 1, "{broken:?}: the person is told");
        assert_eq!(std::fs::read_to_string(&path).unwrap(), broken);
    }
    // once the file is good again the change shows and nothing is said
    std::fs::write(&path, "{}").unwrap();
    let mut p = Settings::new(Arc::new(Config::default()));
    p.config_path = path.clone();
    p.write_cfg("sound.step", json!(9));
    assert_eq!(p.get("sound.step"), json!(9));
    assert!(p.pending.is_empty());
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn search_ranks_names_before_descriptions() {
    let hits = search::search("wallpaper", true, 10);
    assert!(!hits.is_empty());
    assert!(hits.windows(2).all(|w| w[0].score >= w[1].score));
    assert!(search::search("", true, 10).is_empty());
    assert!(search::search("zzzzqqqq", true, 10).is_empty());
}

#[test]
fn hecate_toml_never_writes_the_forbidden_tables() {
    let mut edits = std::collections::BTreeMap::new();
    edits.insert("mouse.sensitivity".to_owned(), json!(0.5));
    edits.insert("focus.followMouse".to_owned(), json!(true));
    let text = hecate::to_toml(&edits);
    assert!(text.contains("sensitivity"));
    assert!(text.contains("followMouse") || text.contains("follow"));
    for banned in ["border.", "animations.", "blur."] {
        assert!(
            !hecate::allowed(&format!("{banned}x")),
            "{banned} must stay hecate's"
        );
    }
}

#[test]
fn hecate_settings_roundtrip_through_files() {
    let dir = std::env::temp_dir().join(format!("hecate-settings-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let mut s = hecate::Settings::new(dir.clone());
    s.loaded = true;
    assert!(s.set("mouse.sensitivity", json!(0.25)));
    assert!(!s.set("mouse.sensitivity", json!(0.25)), "no change, no write");
    assert!(!s.set("border.width", json!(3)), "the frame is not ours");
    let json: Value = serde_json::from_str(&std::fs::read_to_string(s.json_path()).unwrap()).unwrap();
    assert_eq!(json["mouse.sensitivity"], json!(0.25));
    assert!(s.toml_path().exists());
    assert!(s.unset("mouse.sensitivity"));
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn calendars_toml_roundtrips() {
    let accounts = vec![calendars::Account {
        id: "caldav-1".into(),
        kind: "caldav".into(),
        name: "work".into(),
        user: "me".into(),
        url: "https://dav.example/".into(),
        home: "https://dav.example/me/".into(),
        refresh: 15,
        calendars: vec![calendars::Calendar {
            href: "https://dav.example/me/cal/".into(),
            name: "events".into(),
            color: "#aabbcc".into(),
            shown: true,
            writable: true,
            components: vec!["VEVENT".into()],
        }],
    }];
    let text = calendars::to_toml(&accounts);
    assert_eq!(calendars::parse(&text), accounts);
    assert!(calendars::parse("").is_empty());
}

#[test]
fn caldav_calendar_list_is_read() {
    let xml = r#"<d:multistatus xmlns:d="DAV:" xmlns:c="urn:ietf:params:xml:ns:caldav" xmlns:a="http://apple.com/ns/ical/">
<d:response><d:href>/me/cal/</d:href><d:propstat><d:prop>
<d:displayname>events</d:displayname>
<d:resourcetype><d:collection/><c:calendar/></d:resourcetype>
<a:calendar-color>#112233FF</a:calendar-color>
<c:supported-calendar-component-set><c:comp name="VEVENT"/></c:supported-calendar-component-set>
</d:prop><d:status>HTTP/1.1 200 OK</d:status></d:propstat></d:response>
<d:response><d:href>/me/</d:href><d:propstat><d:prop><d:displayname>home</d:displayname>
<d:resourcetype><d:collection/></d:resourcetype></d:prop><d:status>HTTP/1.1 200 OK</d:status></d:propstat></d:response>
</d:multistatus>"#;
    let found = calendars::parse_calendars(xml, "https://dav.example/me/");
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].name, "events");
    assert_eq!(found[0].href, "https://dav.example/me/cal/");
    assert!(!found[0].reminders());
    assert_eq!(
        calendars::resolve("https://dav.example/me/", "/x/"),
        "https://dav.example/x/"
    );
}

#[test]
fn passwords_go_to_curl_on_stdin_not_the_command_line() {
    let cfg = calendars::curl_config(&[("user", Some("me:pa\"ss")), ("silent", None)]);
    assert!(cfg.contains("user = "));
    assert!(cfg.contains("\\\""));
    assert!(cfg.contains("silent"));
}

fn press(p: &mut Settings, key: Key, ctx: &Ctx) {
    let _ = p.key(key, keyboard::Modifiers::empty(), false, ctx);
}

#[test]
fn keys_walk_the_rail_into_a_page_and_back() {
    let ctx = ctx();
    let mut p = Settings::new(ctx.config.clone());
    let _ = p.set_open(true, &ctx);
    assert!(p.open);
    // Tab swaps the home screen for the settings pages.
    press(&mut p, Key::Named(Named::Tab), &ctx);
    assert!(!p.home);
    assert_eq!(p.zone, Zone::Rail);
    let first = p.page.clone();
    press(&mut p, Key::Named(Named::ArrowDown), &ctx);
    assert_ne!(p.page, first);
    // on to a page that starts with a switch: on a number or a text field ← is the row's own
    for _ in 0..p.pages().len() {
        let cols = p.columns();
        let top = items::walk(&cols).into_iter().find(|s| s.focusable());
        if top.is_some_and(|s| matches!(s.ctl, Control::Toggle { .. })) {
            break;
        }
        press(&mut p, Key::Named(Named::ArrowDown), &ctx);
    }
    press(&mut p, Key::Named(Named::ArrowRight), &ctx);
    assert_eq!(p.zone, Zone::Page);
    press(&mut p, Key::Named(Named::ArrowLeft), &ctx);
    assert_eq!(p.zone, Zone::Rail);
    // Typing starts the search; Escape ends it, then closes.
    press(&mut p, Key::Character("b".into()), &ctx);
    assert_eq!(p.zone, Zone::Search);
    press(&mut p, Key::Named(Named::Escape), &ctx);
    assert_ne!(p.zone, Zone::Search);
}

#[test]
fn ipc_and_shortcut_toggle_the_panel() {
    let ctx = ctx();
    let mut p = Settings::new(ctx.config.clone());
    assert_eq!(p.targets(), &["settings"]);
    assert_eq!(p.shortcuts(), &["settingsToggle", "tailscaleToggle"]);
    let _ = p.shortcut("settingsToggle", true, &ctx);
    assert!(p.open);
    let _ = p.shortcut("settingsToggle", false, &ctx);
    assert!(p.open, "release does nothing");
    let _ = p.shortcut("other", true, &ctx);
    assert!(p.open);
    let _ = p.shortcut("settingsToggle", true, &ctx);
    assert!(!p.open);
}

/// Mod+T (the Tailscale popup of the remote-play plan) is Ley's VPN page.
#[test]
fn tailscale_shortcut_opens_and_closes_the_vpn_page() {
    let ctx = ctx();
    let mut p = Settings::new(ctx.config.clone());
    let _ = p.shortcut("tailscaleToggle", true, &ctx);
    assert!(p.open);
    assert_eq!(p.ley_page(), Some(LeyPage::Vpn));
    assert_eq!(p.zone, Zone::Page, "the page takes the keys");
    let _ = p.shortcut("tailscaleToggle", true, &ctx);
    assert!(!p.open);
    // Open on another page: it moves to the VPN page rather than closing.
    let _ = p.shortcut("settingsToggle", true, &ctx);
    p.page = LeyPage::Wifi.id().to_owned();
    let _ = p.shortcut("tailscaleToggle", true, &ctx);
    assert!(p.open);
    assert_eq!(p.ley_page(), Some(LeyPage::Vpn));
}

#[test]
fn the_cakeos_section_shows_only_on_cakeos() {
    let ctx = ctx();
    let mut p = Settings::new(ctx.config.clone());
    let about = model::page_by_id("about").expect("an about page");
    let sections = |p: &Settings| -> Vec<String> {
        p.columns_of(about)
            .into_iter()
            .flatten()
            .filter_map(|e| match e {
                items::Entry::Section(s) => Some(s),
                _ => None,
            })
            .collect()
    };
    p.cakeos_installed = false;
    let off = sections(&p);
    assert!(!off.iter().any(|s| s == model::CAKEOS_SECTION), "{off:?}");
    assert!(
        off.iter().any(|s| s == "shell"),
        "the shell section stays: {off:?}"
    );
    p.cakeos_installed = true;
    assert!(sections(&p).iter().any(|s| s == model::CAKEOS_SECTION));
}

#[test]
fn open_keybinds_from_the_cheat_sheet_leaves_a_search_behind() {
    let ctx = ctx();
    let mut p = Settings::new(ctx.config.clone());
    let _ = p.open_page("general", &ctx);
    press(&mut p, Key::Character("x".into()), &ctx);
    assert_eq!((p.zone, p.query.as_str()), (Zone::Search, "x"));
    // every key looks for hecate's socket again, and the page is only there under hecate
    p.is_hecate = true;
    let call = crate::ipc::Call::new("settings", "open", &["keybinds"])
        .check()
        .unwrap();
    let _ = p.ipc(&call, &ctx);
    assert_eq!(p.page, "keybinds");
    assert_eq!((p.zone, p.query.as_str()), (Zone::Page, ""));
}

#[test]
fn open_network_lands_on_wifi_with_the_keys() {
    let ctx = ctx();
    let mut p = Settings::new(ctx.config.clone());
    let call = crate::ipc::Call::new("settings", "open", &["network"])
        .check()
        .unwrap();
    let _ = p.ipc(&call, &ctx);
    assert!(p.open && !p.home);
    assert_eq!(p.page, "wi-fi");
    assert_eq!(p.zone, Zone::Page, "Ley's pages take the keys at once");
    assert_eq!(p.ley_page(), Some(LeyPage::Wifi));
    // Esc with nothing open on the page: back to the rail, then ↓ walks the network pages
    press(&mut p, Key::Named(Named::Escape), &ctx);
    assert_eq!(p.zone, Zone::Rail);
    press(&mut p, Key::Named(Named::ArrowDown), &ctx);
    assert_eq!(p.page, "ethernet");
    press(&mut p, Key::Named(Named::Enter), &ctx);
    assert_eq!(p.zone, Zone::Page);
    // `open` with no page still just opens
    let mut q = Settings::new(ctx.config.clone());
    let call = crate::ipc::Call::new("settings", "open", &[]).check().unwrap();
    let _ = q.ipc(&call, &ctx);
    assert!(q.open);
    assert_eq!(q.zone, Zone::Rail);
}

#[test]
fn the_rail_meta_of_ley_pages_comes_from_ley() {
    let p = Settings::new(Arc::new(Config::default()));
    let bt = model::page_by_id("bluetooth").unwrap();
    assert_eq!(p.meta(bt), p.ley.meta("bluetooth"));
}

#[test]
fn the_recording_page_estimates_the_replay_buffer_from_its_edits() {
    let mut p = Settings::default();
    let text = p.info_text(model::Info::ReplayMemory);
    assert!(text.starts_with("about "), "{text}");
    assert!(text.ends_with("10 min would be 747 MiB"), "{text}");
    let at_30 = p.info_text(model::Info::ReplayMemory);
    p.shadow
        .insert("screenRecord.replay.seconds".into(), serde_json::json!(120));
    let at_120 = p.info_text(model::Info::ReplayMemory);
    assert_ne!(at_30, at_120);
    p.shadow
        .insert("screenRecord.codec".into(), serde_json::json!("av1"));
    assert_eq!(p.screen_record().codec, "av1");
    assert_eq!(p.meta(model::page_by_id("recording").unwrap()), "av1");
}

#[test]
fn a_held_d_is_one_d() {
    use iced::keyboard::key::{Code, Physical};
    let press = |c: &str, repeat: bool, status: event::Status| {
        super::keys(
            iced::Event::Keyboard(keyboard::Event::KeyPressed {
                key: Key::Character(c.into()),
                modified_key: Key::Character(c.into()),
                physical_key: Physical::Code(Code::KeyD),
                location: keyboard::Location::Standard,
                modifiers: keyboard::Modifiers::SHIFT,
                text: None,
                repeat,
            }),
            status,
            iced::window::Id::unique(),
        )
    };
    use event::Status::{Captured, Ignored};
    let release = |c: &str| {
        super::keys(
            iced::Event::Keyboard(keyboard::Event::KeyReleased {
                key: Key::Character(c.into()),
                modified_key: Key::Character(c.into()),
                physical_key: Physical::Code(Code::KeyD),
                location: keyboard::Location::Standard,
                modifiers: keyboard::Modifiers::SHIFT,
            }),
            Ignored,
            iced::window::Id::unique(),
        )
    };
    // The toolkit's own repeats say `repeat: false`.
    for repeat in [false, true] {
        let mut s = Settings::new(Arc::new(Config::default()));
        let mut new = |m: Option<Message>| {
            let Some(Message::KeyDown(key, _, captured, physical, repeat)) = m else {
                panic!("{m:?}")
            };
            s.new_press(&key, captured, &physical, repeat)
        };
        assert!(new(press("D", false, Ignored)));
        assert!(!new(press("D", repeat, Ignored)), "held ({repeat})");
        assert!(!new(press("d", repeat, Ignored)), "held, Shift let go ({repeat})");
        // In a text field it is only a letter, and moving with a held key still works.
        assert!(new(press("D", repeat, Captured)));
        assert!(new(press("j", repeat, Ignored)));
        let Some(Message::KeyUp(d)) = release("D") else {
            panic!()
        };
        s.held.release(&d);
        let Some(Message::KeyDown(key, _, captured, physical, repeat)) = press("D", false, Ignored) else {
            panic!()
        };
        assert!(s.new_press(&key, captured, &physical, repeat), "pressed again");
    }
}

/// Settings › bar › pinned: ← → walk the icons, and past the first one back to the rail.
#[test]
fn the_pinned_apps_are_walked_with_the_arrows() {
    let mut cfg = Config::default();
    cfg.window_list.enable = true;
    cfg.window_list.pinned = ["kitty", "steam", "firefox"].map(String::from).into();
    let ctx = Ctx::new(Arc::new(cfg));
    let mut p = Settings::new(ctx.config.clone());
    let _ = p.set_open(true, &ctx);
    p.home = false;
    let _ = p.select("bar", &ctx);
    let _ = p.enter_page(&ctx);
    let row = p
        .columns()
        .iter()
        .flatten()
        .find_map(|e| match e {
            items::Entry::Setting(s) if s.name == "pinned" => Some((**s).clone()),
            _ => None,
        })
        .unwrap();
    assert!(row.enabled);
    assert!(matches!(&row.ctl, items::Control::Apps(ids) if ids.len() == 3));
    p.cursor = row.id.clone();
    let press = |p: &mut Settings, arrow| {
        let _ = p.key(Key::Named(arrow), keyboard::Modifiers::empty(), false, &ctx);
        p.sub
    };
    assert_eq!(press(&mut p, Named::ArrowRight), 1);
    assert_eq!(press(&mut p, Named::ArrowRight), 2);
    assert_eq!(press(&mut p, Named::ArrowRight), 2);
    let _ = p.press(&row.id, 0, &ctx);
    assert_eq!((p.sub, p.zone), (0, Zone::Page), "a click picks one");
    press(&mut p, Named::ArrowLeft);
    assert_eq!(p.zone, Zone::Rail);
}

/// The pin of an app that is gone has no menu to unpin it from.
#[test]
fn delete_takes_out_a_pin() {
    let mut cfg = Config::default();
    cfg.window_list.enable = true;
    cfg.window_list.pinned = ["kitty", "gone", "firefox"].map(String::from).into();
    let ctx = Ctx::new(Arc::new(cfg));
    let mut p = Settings::new(ctx.config.clone());
    let _ = p.set_open(true, &ctx);
    p.home = false;
    let _ = p.select("bar", &ctx);
    let _ = p.enter_page(&ctx);
    p.cursor = items::walk(&p.columns())
        .into_iter()
        .find(|s| s.name == "pinned")
        .unwrap()
        .id
        .clone();
    let left = |p: &mut Settings, key| {
        let _ = p.key(Key::Named(key), keyboard::Modifiers::empty(), false, &ctx);
        (p.get("windowList.pinned"), p.sub)
    };
    left(&mut p, Named::ArrowRight);
    assert_eq!(left(&mut p, Named::Delete), (json!(["kitty", "firefox"]), 1));
    assert_eq!(left(&mut p, Named::Delete), (json!(["kitty"]), 0));
    assert_eq!(left(&mut p, Named::Delete), (json!([]), 0));
    assert_eq!(left(&mut p, Named::Delete), (json!([]), 0));
}

/// A page that draws itself does as it likes with a key, so a held one must not get that far.
#[test]
fn a_held_key_is_one_press_on_every_page() {
    use keyboard::key::{Code, Physical};
    let code = Physical::Code(Code::F13);
    let on = |page: &str, zone: Zone, key: &Key| {
        let mut s = Settings::new(Arc::new(Config::default()));
        (s.open, s.home, s.zone, s.page) = (true, false, zone, page.into());
        assert!(s.new_press(key, false, &code, false), "{page}: the first press");
        s.new_press(key, false, &code, false)
    };
    let typed = |c: char| Key::Character(c.to_string().into());
    let named = [
        Named::Enter,
        Named::Space,
        Named::Delete,
        Named::Backspace,
        Named::Escape,
    ];
    let letters = ('a'..='z').chain('A'..='Z').chain('0'..='9');
    let acts: Vec<Key> = letters
        .filter(|c| !"hjklHJKL".contains(*c))
        .map(typed)
        .chain(named.map(Key::Named))
        .collect();
    let arrows = [
        Named::ArrowUp,
        Named::ArrowDown,
        Named::ArrowLeft,
        Named::ArrowRight,
        Named::PageDown,
        Named::Tab,
    ];
    let moves: Vec<Key> = "hjklJ+-"
        .chars()
        .map(typed)
        .chain(arrows.map(Key::Named))
        .collect();
    for page in model::PAGES {
        for key in &acts {
            assert!(!on(page.id, Zone::Page, key), "{}: {key:?}", page.id);
        }
        for key in &moves {
            assert!(on(page.id, Zone::Page, key), "{}: {key:?}", page.id);
        }
    }
    assert!(on("sound", Zone::Rail, &typed('x')), "the rail searches for it");
}

/// Presses Enter on every stop of the pages that draw their own switches, and holds it.
#[test]
fn a_held_enter_flips_no_switch_twice_on_pages_that_draw_themselves() {
    use keyboard::key::{Code, Physical};
    let ctx = ctx();
    for page in ["sound", "notifications", "region"] {
        let dir = tempfile::tempdir().unwrap();
        let mut p = Settings::new(ctx.config.clone());
        p.config_path = dir.path().join("config.json");
        p.hecate = hecate::Settings::new(dir.path().join("hecate"));
        p.hecate.load();
        let _ = p.set_open(true, &ctx);
        p.is_hecate = true;
        (p.home, p.page, p.zone) = (false, page.into(), Zone::Page);
        let saved = |p: &Settings| {
            (
                std::fs::read_to_string(&p.config_path).unwrap_or_default(),
                p.hecate.edits.clone(),
            )
        };
        let mut flips = 0;
        for stop in 0..20 {
            let was = saved(&p);
            let _ = p.route(enter_down(), &ctx);
            let once = saved(&p);
            flips += usize::from(once != was);
            for _ in 0..3 {
                let _ = p.route(enter_down(), &ctx);
                assert_eq!(saved(&p), once, "{page}: stop {stop}");
            }
            let _ = p.route(Message::KeyUp(Physical::Code(Code::Enter)), &ctx);
            press(&mut p, Key::Named(Named::ArrowDown), &ctx);
        }
        assert!(flips > 0, "{page}: Enter changes something");
    }
}

/// An answer to a panel that is off is dropped, so it is asked for again.
#[test]
fn the_machine_is_asked_again_after_the_panel_was_off() {
    let ctx = ctx();
    let mut p = Settings::new(ctx.config.clone());
    assert_eq!((p.fetch_info().units(), p.fetch_cakeos().units()), (1, 1));
    let _ = p.event(&Event::Enabled(false), &ctx);
    assert_eq!((p.fetch_info().units(), p.fetch_cakeos().units()), (1, 1));
}

/// The screens may still be black: seen or not, nothing keeps in the first two seconds.
#[test]
fn a_layout_is_not_kept_while_the_screens_change() {
    let ctx = ctx();
    let mut p = asked_to_keep(&ctx);
    p.orrery.seen_long_ago();
    let _ = p.update(Message::Orrery(orrery::Msg::Keep), &ctx);
    let _ = p.update(enter_down(), &ctx);
    assert!(!p.orrery.pending.as_ref().unwrap().answered);
}

/// Mouse, keyboard and tablet rows whose value Nix sets after the page's own file.
#[test]
fn a_row_only_nix_can_change_takes_y_and_enter() {
    let ctx = ctx();
    let dir = tempfile::tempdir().unwrap();
    let mut p = Settings::new(ctx.config.clone());
    p.hecate = hecate::Settings::new(dir.path().to_owned());
    p.hecate.load();
    let _ = p.set_open(true, &ctx);
    p.is_hecate = true;
    p.home = false;
    p.page = "keyboard".into();
    p.zone = Zone::Page;
    p.hecate.nix = source::Nix::after("[keyboard]\nrepeat_rate = 40\n");
    p.options.root = dir.path().to_owned();
    let file = dir.path().join("etc/nixos/configuration.nix");
    std::fs::create_dir_all(file.parent().unwrap()).unwrap();
    std::fs::write(&file, "").unwrap();
    let row = items::walk(&p.columns())
        .into_iter()
        .find(|r| r.option.is_some())
        .expect("a dashed row")
        .clone();
    p.cursor = row.id.clone();

    // `page_key`, not `key`, which would look for a hecate and drop its pages
    let on_page = |p: &mut Settings, key| {
        let _ = p.page_key(key, keyboard::Modifiers::empty(), false, &ctx);
    };
    on_page(&mut p, Key::Character("y".into()));
    assert_eq!(
        p.options.words("extraConfigFiles", true),
        "extraConfigFiles · copied"
    );
    // its control stays as it is
    on_page(&mut p, Key::Named(Named::ArrowRight));
    assert!(p.hecate.edits.is_empty());

    // held, Enter opens one window; the toolkit's own repeats say `repeat: false`
    let enter = Key::Named(Named::Enter);
    let code = keyboard::key::Physical::Code(keyboard::key::Code::Enter);
    for _ in 0..3 {
        p.new_press(&enter, false, &code, false);
        on_page(&mut p, enter.clone());
    }
    let open = vec!["hecate-scribe".to_owned(), file.to_string_lossy().into_owned()];
    assert_eq!(
        p.options.did,
        [vec!["copy".to_owned(), "extraConfigFiles".to_owned()], open]
    );

    on_page(&mut p, Key::Named(Named::ArrowLeft));
    assert_eq!(p.zone, Zone::Rail);
}

#[test]
fn a_text_row_only_nix_can_change_is_not_typed_into() {
    let ctx = ctx();
    let dir = tempfile::tempdir().unwrap();
    let mut p = Settings::new(ctx.config.clone());
    p.hecate = hecate::Settings::new(dir.path().to_owned());
    p.hecate.load();
    let _ = p.set_open(true, &ctx);
    p.is_hecate = true;
    p.home = false;
    p.page = "keyboard".into();
    p.zone = Zone::Page;
    let _ = p.focus_row("keyboard:other", &ctx);
    assert!(p.edit.is_some(), "a row of the page's own is");
    p.edit = None;
    p.hecate.nix = source::Nix::after("[keyboard]\noptions = \"altwin:swap_lalt_lwin\"\n");
    let _ = p.focus_row("keyboard:other", &ctx);
    assert_eq!(p.edit, None);
}

/// The displays page with a new layout on screen and "keep these settings?" asked.
fn asked_to_keep(ctx: &Ctx) -> Settings {
    let mut p = Settings::new(ctx.config.clone());
    let _ = p.set_open(true, ctx);
    (p.home, p.page, p.zone) = (false, "displays".into(), Zone::Page);
    let now = std::time::Instant::now();
    p.orrery.screens = vec![orrery::test_screen("DP-1", 2560, 1440, 0, 0)];
    p.orrery.draft = p.orrery.screens.clone();
    p.orrery.loaded = true;
    p.orrery.pending = Some(orrery::Pending {
        before: p.orrery.screens.clone(),
        paths: vec![],
        started: now,
        deadline: now + Duration::from_secs(15),
        generation: 1,
        answered: false,
    });
    p.orrery.busy = true;
    let _ = p.update(Message::Orrery(orrery::Msg::Applied(Ok(()))), ctx);
    p
}

fn enter_down() -> Message {
    use keyboard::key::{Code, Physical};
    Message::KeyDown(
        Key::Named(Named::Enter),
        keyboard::Modifiers::empty(),
        false,
        Physical::Code(Code::Enter),
        false,
    )
}

/// The Enter that applied a layout repeats while the screens change, and the toolkit's repeats say
/// `repeat: false`. Kept unseen, a layout no screen shows would be remembered.
#[test]
fn a_held_enter_keeps_no_new_layout() {
    let ctx = ctx();
    let mut p = asked_to_keep(&ctx);
    for _ in 0..5 {
        let _ = p.update(enter_down(), &ctx);
    }
    assert!(!p.orrery.pending.as_ref().unwrap().answered);
    // going back needs no wait
    press(&mut p, Key::Named(Named::Escape), &ctx);
    assert!(p.orrery.pending.as_ref().unwrap().answered);
}

/// The wait counts from when the question shows, and a new press after it keeps.
#[test]
fn a_layout_is_kept_once_it_was_seen() {
    let ctx = ctx();
    let drawn = |p: &mut Settings| {
        let said = {
            let mut ui = haiiro_iced::testing::Ui::sized(orrery::view::body(p), iced::Size::new(1200., 800.));
            let mut said = ui.send(&[haiiro_iced::testing::redraw()]);
            said.extend(ui.send(&[haiiro_iced::testing::redraw()]));
            said
        };
        for m in said {
            let _ = p.update(m, &ctx);
        }
    };
    let enter = keyboard::key::Physical::Code(keyboard::key::Code::Enter);
    for click in [false, true] {
        let mut p = asked_to_keep(&ctx);
        let _ = p.update(enter_down(), &ctx);
        drawn(&mut p);
        std::thread::sleep(Duration::from_millis(2100));
        drawn(&mut p);
        let _ = p.update(Message::Orrery(orrery::Msg::Keep), &ctx);
        let _ = p.update(enter_down(), &ctx);
        assert!(!p.orrery.pending.as_ref().unwrap().answered, "still held");
        std::thread::sleep(Duration::from_millis(1100));
        let _ = p.update(Message::KeyUp(enter), &ctx);
        if click {
            let _ = p.update(Message::Orrery(orrery::Msg::Keep), &ctx);
        } else {
            let _ = p.update(enter_down(), &ctx);
        }
        assert!(p.orrery.pending.as_ref().unwrap().answered, "click {click}");
    }
}

#[test]
fn a_click_at_once_keeps_no_new_layout() {
    let ctx = ctx();
    let mut p = asked_to_keep(&ctx);
    let _ = p.update(Message::Orrery(orrery::Msg::Keep), &ctx);
    assert!(!p.orrery.pending.as_ref().unwrap().answered);
}

/// "90210" is a place, and a row that holds text keeps it as text.
#[test]
fn what_a_row_writes_keeps_its_type() {
    let dir = tempfile::tempdir().unwrap();
    let mut p = Settings::new(Arc::new(Config::default()));
    p.config_path = dir.path().join("config.json");
    for text in ["90210", "true"] {
        p.write_cfg("bar.weather.city", json!(text));
        let file: Value = serde_json::from_slice(&std::fs::read(&p.config_path).unwrap()).unwrap();
        assert_eq!(file["bar"]["weather"]["city"], json!(text));
    }
    p.write_cfg("launcher.aliases", json!({ "7": "7" }));
    let file: Value = serde_json::from_slice(&std::fs::read(&p.config_path).unwrap()).unwrap();
    assert_eq!(file["launcher"]["aliases"]["7"], json!("7"));
}

/// A row writes 80 and the config reads it as 80.0: the same, so the row follows the file again.
#[test]
fn a_whole_number_is_taken_back_from_the_config() {
    let mut p = Settings::new(Arc::new(Config::default()));
    p.shadow.insert("audio.protection.maxAllowed".into(), json!(80));
    let mut cfg = Config::default();
    cfg.audio.protection.max_allowed = 80.0;
    p.sync(&Ctx::new(Arc::new(cfg)));
    assert!(p.shadow.is_empty(), "{:?}", p.shadow);
}

/// Left waiting, the next keys pressed on any page would be taken for the shortcut.
#[test]
fn leaving_the_shortcuts_page_stops_the_wait_for_a_chord() {
    let ctx = ctx();
    let waiting = || {
        let mut p = Settings::new(ctx.config.clone());
        let _ = p.set_open(true, &ctx);
        (p.home, p.page, p.zone) = (false, "shortcuts".into(), Zone::Page);
        p.clients.listen = Some(("app".into(), "id".into()));
        p
    };
    for away in [
        Message::Go(true),
        Message::Select("about".into()),
        Message::Open("sound"),
        Message::Close,
    ] {
        let mut p = waiting();
        let _ = p.update(away.clone(), &ctx);
        assert_eq!(p.clients.listen, None, "{away:?}");
    }
    let mut p = waiting();
    let _ = p.event(&Event::Enabled(false), &ctx);
    assert_eq!(p.clients.listen, None, "switched off");
    // while the page is up it waits
    let mut p = waiting();
    let _ = p.update(Message::Nothing, &ctx);
    assert!(p.clients.listen.is_some());
}

/// Held, Enter would flip a switch as often as the keyboard repeats.
#[test]
fn a_held_enter_flips_a_switch_once() {
    let ctx = ctx();
    let dir = tempfile::tempdir().unwrap();
    let mut p = Settings::new(ctx.config.clone());
    p.config_path = dir.path().join("config.json");
    let _ = p.set_open(true, &ctx);
    (p.home, p.page, p.zone) = (false, "bar".into(), Zone::Page);
    let (id, key) = items::walk(&p.columns())
        .into_iter()
        .find_map(|s| match (&s.ctl, &s.op) {
            (Control::Toggle { .. }, Op::Cfg(key)) if s.enabled => Some((s.id.clone(), key.clone())),
            _ => None,
        })
        .unwrap();
    p.cursor = id;
    let before = p.get(&key);
    for _ in 0..4 {
        let _ = p.update(enter_down(), &ctx);
    }
    assert_eq!(p.get(&key), json!(!before.as_bool().unwrap()));
    let up = Message::KeyUp(keyboard::key::Physical::Code(keyboard::key::Code::Enter));
    let _ = p.update(up, &ctx);
    let _ = p.update(enter_down(), &ctx);
    assert_eq!(p.get(&key), before);
}

/// The file also holds where every widget stands.
#[test]
fn a_profile_is_not_written_over_a_broken_state() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("state/desktop-widgets.json");
    write_profile(&path, "elf", "bard").unwrap();
    std::fs::write(&path, r#"{"places":{"clock":[1,2]}}"#).unwrap();
    write_profile(&path, "elf", "bard").unwrap();
    let st: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    assert_eq!(st["places"]["clock"], json!([1, 2]));
    assert_eq!(st["profile"]["race"], json!("elf"));
    for broken in ["", "{\"places\":", "[]"] {
        std::fs::write(&path, broken).unwrap();
        assert!(write_profile(&path, "elf", "bard").is_err(), "{broken:?}");
        assert_eq!(std::fs::read_to_string(&path).unwrap(), broken);
    }
}

/// Opening the settings twice while the first answers are out asks nothing again.
#[test]
fn the_machine_is_asked_one_at_a_time() {
    let ctx = ctx();
    let mut p = Settings::new(ctx.config.clone());
    assert_eq!((p.fetch_info().units(), p.fetch_cakeos().units()), (1, 1));
    assert_eq!((p.fetch_info().units(), p.fetch_cakeos().units()), (0, 0));
    let _ = p.update(Message::SystemInfo(Default::default()), &ctx);
    let _ = p.update(Message::Cakeos(None), &ctx);
    assert_eq!((p.fetch_info().units(), p.fetch_cakeos().units()), (1, 1));
}
