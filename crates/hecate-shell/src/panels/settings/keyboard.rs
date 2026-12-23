//! Settings › keyboard: layouts and their order and variants, a layout per window or for all,
//! the keys xkb can remap (Caps, Compose, switching layouts), repeat and num lock.
//!
//! Everything is hecate's `[keyboard]`, saved to `shell.toml` ([`super::slot`]).

#[path = "keyboard/xkb.rs"]
mod xkb;

use std::cell::RefCell;
use std::collections::{BTreeSet, HashMap};

use haiiro_iced::Ink;
use haiiro_iced::iced::Task;
use serde_json::{Value, json};
use xkbcommon::xkb as xkbc;

use super::Settings;
use super::items::{Column, Entry, json_num};
use super::model::{Body, Group, HECATE_NOTE, Page};
use super::pointer::edit;
use super::slot::{Slot, SlotId, Use};
use crate::config::schema::section;
use crate::core::panel::Ctx;
use xkb::Rules;

section! {
    /// The shell's own settings for this page (`keyboard`).
    pub struct Keyboard {}
}

pub const PAGE: Page = Page {
    id: "keyboard",
    group: Group::Hecate,
    keywords: "layout variant repeat delay caps compose numlock xkb language",
    note: HECATE_NOTE,
    body: Body::Slot(SlotId::Keyboard),
    hidden: false,
};

/// The most layouts one xkb keymap holds.
const MAX_LAYOUTS: usize = 4;

const LAYOUT: &str = "keyboard.layout";
const VARIANT: &str = "keyboard.variant";
const OPTIONS: &str = "keyboard.options";
const SCOPE: &str = "keyboard.layout_scope";
const RATE: &str = "keyboard.repeat_rate";
const DELAY: &str = "keyboard.repeat_delay";
const NUMLOCK: &str = "keyboard.numlock";

/// The option groups the page offers: (option, label). "" is leaving the key alone.
type Choices = &'static [(&'static str, &'static str)];

const CAPS: Choices = &[
    ("", "caps lock"),
    ("caps:escape", "escape"),
    ("ctrl:nocaps", "control"),
    ("caps:swapescape", "swapped with escape"),
    ("caps:super", "super"),
    ("caps:none", "nothing"),
];

const COMPOSE: Choices = &[
    ("", "none"),
    ("compose:ralt", "right alt"),
    ("compose:rctrl", "right ctrl"),
    ("compose:rwin", "right super"),
    ("compose:menu", "menu"),
    ("compose:caps", "caps lock"),
];

const SWITCH: Choices = &[
    ("", "no key"),
    ("grp:alt_shift_toggle", "alt + shift"),
    ("grp:ctrl_shift_toggle", "ctrl + shift"),
    ("grp:alts_toggle", "both alts"),
    ("grp:caps_toggle", "caps lock"),
];

/// Which of the page's groups an xkb option belongs to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    Caps,
    Compose,
    Switch,
    Other,
}

fn kind(option: &str) -> Kind {
    if option.starts_with("caps:") || matches!(option, "ctrl:nocaps" | "ctrl:swapcaps") {
        Kind::Caps
    } else if option.starts_with("compose:") {
        Kind::Compose
    } else if option.starts_with("grp:") {
        Kind::Switch
    } else {
        Kind::Other
    }
}

fn split(options: &str) -> Vec<&str> {
    options
        .split(',')
        .map(str::trim)
        .filter(|o| !o.is_empty())
        .collect()
}

/// The first option of a group, or "".
fn chosen(options: &str, group: Kind) -> &str {
    split(options)
        .into_iter()
        .find(|o| kind(o) == group)
        .unwrap_or("")
}

/// `options` with the whole of `group` replaced by `new` (which may be several, or none).
fn replaced(options: &str, group: Kind, new: &str) -> String {
    let mut out: Vec<&str> = split(options).into_iter().filter(|o| kind(o) != group).collect();
    out.extend(split(new));
    out.join(",")
}

/// `options` after `new` was picked for `group`: Caps Lock can do one thing only, so picking a
/// job for it frees it of the others.
fn picked(options: &str, group: Kind, new: &str) -> String {
    let mut out = replaced(options, group, new);
    if matches!(new, "compose:caps" | "grp:caps_toggle") && group != Kind::Caps {
        out = replaced(&out, Kind::Caps, "");
    }
    if group == Kind::Caps && !new.is_empty() {
        if chosen(&out, Kind::Compose) == "compose:caps" {
            out = replaced(&out, Kind::Compose, "");
        }
        if chosen(&out, Kind::Switch) == "grp:caps_toggle" {
            out = replaced(&out, Kind::Switch, "");
        }
    }
    out
}

/// The labels of a group, and where `current` is in them: one the page doesn't know is kept, at
/// the end.
fn labels_of(choices: Choices, current: &str) -> (Vec<(String, String)>, usize) {
    let mut all: Vec<(String, String)> = choices
        .iter()
        .map(|(o, l)| ((*o).to_owned(), (*l).to_owned()))
        .collect();
    let at = match all.iter().position(|(o, _)| o == current) {
        Some(i) => i,
        None => {
            all.push((current.to_owned(), current.to_owned()));
            all.len() - 1
        }
    };
    (all, at)
}

#[derive(Default)]
pub struct State {
    rules: Rules,
    /// The layouts hecate has loaded, by name, for when the config names none.
    loaded: Vec<String>,
    /// Why the last typed layout wasn't added.
    error: Option<String>,
    reload: edit::Reload,
}

#[derive(Debug, Clone)]
pub enum Msg {
    Reload(edit::Msg),
    Loaded(Vec<String>),
}

impl State {
    /// The (code, variant) of each layout: the config's, else what hecate loaded by itself.
    fn layouts(&self, settings: &Settings) -> Vec<(String, String)> {
        let codes = edit::text(settings, LAYOUT);
        if codes.trim().is_empty() {
            return self.loaded.iter().filter_map(|n| self.rules.by_name(n)).collect();
        }
        pairs(&codes, &edit::text(settings, VARIANT))
    }

    fn save_layouts(&mut self, settings: &mut Settings, layouts: &[(String, String)]) -> Task<Msg> {
        let codes: Vec<&str> = layouts.iter().map(|(c, _)| c.as_str()).collect();
        let variants: Vec<&str> = layouts.iter().map(|(_, v)| v.as_str()).collect();
        let changed = match nix_layouts(settings) {
            // back to what Nix says, however it writes it: no variant and "," are the same
            Some((nix, codes_text, variants_text)) if nix == layouts => settings
                .hecate
                .give_back(&[(LAYOUT, json!(codes_text)), (VARIANT, json!(variants_text))]),
            _ => settings.hecate.set_together(&[
                (LAYOUT, json!(codes.join(","))),
                (VARIANT, json!(variants.join(","))),
            ]),
        };
        self.reload.after(changed).map(Msg::Reload)
    }

    fn put_options(&mut self, settings: &mut Settings, options: &str) -> Task<Msg> {
        // xkb options are a set: Nix's own in another order are still Nix's
        let nix = settings.hecate.nix.value(OPTIONS);
        let changed = match nix.and_then(Value::as_str) {
            Some(nix) if sorted(nix) == sorted(options) => {
                let nix = nix.to_owned();
                settings.hecate.give_back(&[(OPTIONS, json!(nix))])
            }
            _ => settings.hecate.set(OPTIONS, json!(options)),
        };
        self.reload.after(changed).map(Msg::Reload)
    }

    fn put(&mut self, settings: &mut Settings, path: &str, value: Value) -> Task<Msg> {
        let changed = settings.hecate.set(path, value);
        self.reload.after(changed).map(Msg::Reload)
    }

    fn add(&mut self, settings: &mut Settings, typed: &str) -> Task<Msg> {
        let found = if self.rules.layouts.is_empty() {
            // no list to look in: a code as it is
            let code = typed.trim().to_lowercase();
            if (2..=8).contains(&code.len()) && code.chars().all(|c| c.is_ascii_lowercase()) {
                Ok((code, String::new()))
            } else {
                Err("Type a layout's code, like us or de.".to_owned())
            }
        } else {
            self.rules.find_typed(typed)
        };
        let mut layouts = self.layouts(settings);
        match found {
            Ok(l) if layouts.contains(&l) => self.error = Some("It is in the list already.".into()),
            Ok(l) if layouts.len() < MAX_LAYOUTS => {
                self.error = None;
                layouts.push(l);
                return self.save_layouts(settings, &layouts);
            }
            Ok(_) => self.error = Some(format!("A keyboard holds {MAX_LAYOUTS} layouts.")),
            Err(e) => self.error = Some(e),
        }
        Task::none()
    }

    fn layout_rows(&self, settings: &Settings) -> Column {
        let layouts = self.layouts(settings);
        let mut out = vec![Entry::Section("layouts".into())];
        if edit::text(settings, LAYOUT).trim().is_empty() {
            out.push(edit::note(
                "No layout is set, so the system's default is used.",
                Ink::Muted,
            ));
        }
        for (i, (code, variant)) in layouts.iter().enumerate() {
            let known = self.rules.layout(code);
            let name = known.map_or_else(|| code.clone(), |l| l.name.clone());
            let id = format!("keyboard:layout:{i}");
            let key = format!("layout:{i}");
            let labels: &[&str] = match (i, layouts.len()) {
                (_, 1) => &[],
                (0, _) => &["remove"],
                _ => &["up", "remove"],
            };
            let desc = if i == 0 {
                format!("{code} · the one you start with")
            } else {
                code.clone()
            };
            let s = edit::described(edit::buttons(&id, &name, &key, labels), desc);
            out.push(edit::row(settings, s, &edit::one(LAYOUT)));
            let Some(known) = known.filter(|l| !l.variants.is_empty()) else {
                continue;
            };
            let shown = if variant.is_empty() {
                "standard".to_owned()
            } else {
                known
                    .variants
                    .iter()
                    .find(|(v, _)| v == variant)
                    .map_or_else(|| variant.clone(), |(_, n)| n.clone())
            };
            let s = edit::spin(
                &format!("keyboard:variant:{i}"),
                "variant",
                &format!("variant:{i}"),
                shown,
            );
            out.push(edit::row(settings, s, &edit::one(VARIANT)));
        }
        if layouts.len() < MAX_LAYOUTS {
            let s = edit::field("keyboard:add", "add layout", "add", "", "de, or German", true);
            out.push(Entry::Setting(Box::new(edit::described(
                s,
                "A layout's code or name.",
            ))));
        }
        if let Some(e) = &self.error {
            out.push(edit::note(e, Ink::Love));
        }
        if !layouts.is_empty() && !layouts.iter().any(|(code, variant)| types_latin(code, variant)) {
            out.push(edit::note(
                "No layout here types all of a to z, so some letter shortcuts won't work and a \
                 Latin password may not be typeable at login. Keep one, such as us.",
                Ink::Gold,
            ));
        }

        out.push(Entry::Section("switching".into()));
        let options = edit::text(settings, OPTIONS);
        let (all, at) = labels_of(SWITCH, chosen(&options, Kind::Switch));
        let s = edit::spin(
            "keyboard:switch",
            "switch layouts with",
            "switch",
            all[at].1.clone(),
        );
        out.push(edit::row(settings, s, &edit::one(OPTIONS)));
        let per_window = edit::text(settings, SCOPE) == "window";
        let s = edit::segments(
            "keyboard:scope",
            "a layout for",
            "scope",
            &["all windows", "each window"],
            usize::from(per_window),
        );
        out.push(edit::row(settings, s, &edit::one(SCOPE)));
        if [LAYOUT, VARIANT, SCOPE]
            .iter()
            .any(|p| settings.hecate.edits.contains_key(*p))
        {
            out.push(edit::reset_row("keyboard:reset:layouts", "reset:layouts"));
        }
        out
    }

    fn key_rows(&self, settings: &Settings) -> Column {
        let edited = |p: &str| settings.hecate.edits.contains_key(p);
        let options = edit::text(settings, OPTIONS);
        let mut out = vec![Entry::Section("keys".into())];
        for (id, name, key, choices, group) in [
            ("keyboard:caps", "caps lock is", "caps", CAPS, Kind::Caps),
            (
                "keyboard:compose",
                "compose key",
                "compose",
                COMPOSE,
                Kind::Compose,
            ),
        ] {
            let (all, at) = labels_of(choices, chosen(&options, group));
            let mut s = edit::spin(id, name, key, all[at].1.clone());
            if group == Kind::Compose {
                s = edit::described(s, "Press it, then two keys: ' and e make é.");
            }
            out.push(edit::row(settings, s, &edit::one(OPTIONS)));
        }
        let other: Vec<&str> = split(&options)
            .into_iter()
            .filter(|o| kind(o) == Kind::Other)
            .collect();
        let s = edit::field(
            "keyboard:other",
            "other options",
            "other",
            &other.join(","),
            "altwin:swap_lalt_lwin",
            false,
        );
        let s = edit::described(s, "More xkb options, separated by commas.");
        out.push(edit::row(settings, s, &edit::one(OPTIONS)));

        out.push(Entry::Section("typing".into()));
        let rate = edit::first(settings, &[RATE.into()], json!(25))
            .as_i64()
            .unwrap_or(25);
        let text = if rate == 0 {
            "off".to_owned()
        } else {
            format!("{rate} /s")
        };
        let s = edit::spin("keyboard:rate", "key repeat", "rate", text);
        out.push(edit::row(settings, s, &edit::one(RATE)));
        let delay = edit::first(settings, &[DELAY.into()], json!(600))
            .as_i64()
            .unwrap_or(600);
        let s = edit::spin("keyboard:delay", "repeat delay", "delay", format!("{delay} ms"));
        let s = edit::described(s, "How long a key is held before it repeats.");
        out.push(edit::row(settings, s, &edit::one(DELAY)));
        let on = edit::first(settings, &[NUMLOCK.into()], json!(false)) == json!(true);
        let s = edit::toggle("keyboard:numlock", "num lock on", "numlock", on);
        out.push(edit::row(settings, s, &edit::one(NUMLOCK)));
        if [OPTIONS, RATE, DELAY, NUMLOCK].iter().any(|p| edited(p)) {
            out.push(edit::reset_row("keyboard:reset:keys", "reset:keys"));
        }
        out
    }

    /// A step of a spin of options.
    fn step_option(&mut self, settings: &mut Settings, choices: Choices, group: Kind, dir: i32) -> Task<Msg> {
        let options = edit::text(settings, OPTIONS);
        let (all, at) = labels_of(choices, chosen(&options, group));
        let next = &all[edit::step(at, dir, all.len())].0;
        self.put_options(settings, &picked(&options, group, next))
    }

    fn step_variant(&mut self, settings: &mut Settings, index: usize, dir: i32) -> Task<Msg> {
        let mut layouts = self.layouts(settings);
        let Some((code, variant)) = layouts.get_mut(index) else {
            return Task::none();
        };
        let Some(known) = self.rules.layout(code) else {
            return Task::none();
        };
        // "standard" is before the first variant
        let at = known
            .variants
            .iter()
            .position(|(v, _)| v == variant)
            .map_or(0, |i| i + 1);
        let next = edit::step(at, dir, known.variants.len() + 1);
        *variant = match next {
            0 => String::new(),
            n => known.variants[n - 1].0.clone(),
        };
        self.save_layouts(settings, &layouts)
    }

    fn step_number(
        &mut self,
        settings: &mut Settings,
        path: &str,
        fallback: i64,
        (from, to, step): (i64, i64, i64),
        dir: i32,
    ) -> Task<Msg> {
        let now = edit::first(settings, &[path.into()], json!(fallback))
            .as_i64()
            .unwrap_or(fallback);
        let next = (now + i64::from(dir) * step).clamp(from, to);
        self.put(settings, path, json_num(next as f64))
    }
}

/// The (code, variant) of each layout in two comma lists, a variant left out being none.
fn pairs(codes: &str, variants: &str) -> Vec<(String, String)> {
    let mut variants = variants.split(',');
    codes
        .split(',')
        .map(|c| {
            (
                c.trim().to_owned(),
                variants.next().unwrap_or("").trim().to_owned(),
            )
        })
        .filter(|(c, _)| !c.is_empty())
        .collect()
}

/// The (code, variant) pairs, and the two lists they came from.
type Layouts = (Vec<(String, String)>, String, String);

/// The layouts Nix sets, and its two lists as it writes them.
fn nix_layouts(settings: &Settings) -> Option<Layouts> {
    let text = |path| {
        let value = settings.hecate.nix.value(path)?;
        value.as_str().map(str::to_owned)
    };
    let codes = text(LAYOUT)?;
    let variants = text(VARIANT).unwrap_or_default();
    Some((pairs(&codes, &variants), codes, variants))
}

/// Options in one order, to compare them as the set they are.
fn sorted(options: &str) -> Vec<&str> {
    let mut all = split(options);
    all.sort_unstable();
    all.dedup();
    all
}

/// Whether a layout types a to z, asked of its keymap once.
fn types_latin(code: &str, variant: &str) -> bool {
    thread_local! {
        static SEEN: RefCell<HashMap<(String, String), bool>> = RefCell::default();
    }
    let layout = (code.to_owned(), variant.to_owned());
    if let Some(known) = SEEN.with_borrow(|seen| seen.get(&layout).copied()) {
        return known;
    }
    let types = compiled_types_latin(code, variant);
    SEEN.with_borrow_mut(|seen| seen.insert(layout, types));
    types
}

fn compiled_types_latin(code: &str, variant: &str) -> bool {
    let context = xkbc::Context::new(xkbc::CONTEXT_NO_FLAGS);
    // a layout xkbcommon can't compile is not one this page can judge
    let Some(keymap) = xkbc::Keymap::new_from_names(
        &context,
        "",
        "",
        code,
        variant,
        None,
        xkbc::KEYMAP_COMPILE_NO_FLAGS,
    ) else {
        return true;
    };
    let mut missing: BTreeSet<char> = ('a'..='z').collect();
    keymap.key_for_each(|keymap, key| {
        // as typed plain or with shift
        for level in 0..keymap.num_levels_for_key(key, 0).min(2) {
            for sym in keymap.key_get_syms_by_level(key, 0, level) {
                if let Some(c) = char::from_u32(xkbc::keysym_to_utf32(*sym)) {
                    missing.remove(&c);
                }
            }
        }
    });
    missing.is_empty()
}

fn index_of(key: &str) -> Option<(&str, usize)> {
    let (what, i) = key.split_once(':')?;
    Some((what, i.parse().ok()?))
}

impl Slot for State {
    type Msg = Msg;

    const ENTRIES: &'static [(&'static str, &'static str, &'static str)] = &[
        ("layouts", "add layout", "Layouts, their order and variants."),
        ("switching", "switch layouts with", ""),
        ("switching", "a layout for", "All windows or each window."),
        ("keys", "caps lock is", "Escape, control and more."),
        ("keys", "compose key", "Type accented letters."),
        ("keys", "other options", "More xkb options."),
        ("typing", "key repeat", ""),
        ("typing", "repeat delay", ""),
        ("typing", "num lock on", ""),
    ];

    fn columns(&self, settings: &Settings) -> Vec<Column> {
        vec![self.layout_rows(settings), self.key_rows(settings)]
    }

    fn used(&mut self, settings: &mut Settings, key: &str, what: Use, _ctx: &Ctx) -> Task<Msg> {
        if let Some(path) = edit::changed_at(key) {
            // a layout and its variants go back together
            let pair = [LAYOUT, VARIANT];
            let changed = edit::drop_edits(settings, |p| {
                p == path || (pair.contains(&path) && pair.contains(&p))
            });
            return self.reload.after(changed).map(Msg::Reload);
        }
        match (key, what) {
            ("add", Use::Text(typed)) => self.add(settings, &typed),
            ("switch", Use::Step(dir, _)) => self.step_option(settings, SWITCH, Kind::Switch, dir),
            ("caps", Use::Step(dir, _)) => self.step_option(settings, CAPS, Kind::Caps, dir),
            ("compose", Use::Step(dir, _)) => self.step_option(settings, COMPOSE, Kind::Compose, dir),
            ("other", Use::Text(typed)) => {
                let new: String = typed.chars().filter(|c| !c.is_whitespace()).collect();
                if split(&new)
                    .iter()
                    .any(|o| !o.contains(':') || kind(o) != Kind::Other)
                {
                    self.error = Some(
                        "Other options look like group:name; Caps, Compose and switching have rows.".into(),
                    );
                    return Task::none();
                }
                self.error = None;
                let options = edit::text(settings, OPTIONS);
                self.put_options(settings, &replaced(&options, Kind::Other, &new))
            }
            ("scope", Use::Pick(i)) => {
                let scope = if i == 1 { "window" } else { "global" };
                self.put(settings, SCOPE, json!(scope))
            }
            ("rate", Use::Step(dir, _)) => self.step_number(settings, RATE, 25, (0, 100, 5), dir),
            ("delay", Use::Step(dir, _)) => self.step_number(settings, DELAY, 600, (100, 2000, 50), dir),
            ("numlock", Use::Toggle(on)) => self.put(settings, NUMLOCK, json!(on)),
            ("reset:layouts", Use::Press(_)) => {
                self.error = None;
                let changed = edit::drop_edits(settings, |p| [LAYOUT, VARIANT, SCOPE].contains(&p));
                self.reload.after(changed).map(Msg::Reload)
            }
            ("reset:keys", Use::Press(_)) => {
                let changed = edit::drop_edits(settings, |p| [OPTIONS, RATE, DELAY, NUMLOCK].contains(&p));
                self.reload.after(changed).map(Msg::Reload)
            }
            (key, what) => match (index_of(key), what) {
                (Some(("layout", i)), Use::Press(button)) => {
                    let mut layouts = self.layouts(settings);
                    if i >= layouts.len() || layouts.len() < 2 {
                        return Task::none();
                    }
                    // the first row has no "up"
                    if i > 0 && button == 0 {
                        layouts.swap(i - 1, i);
                    } else {
                        layouts.remove(i);
                    }
                    self.save_layouts(settings, &layouts)
                }
                (Some(("variant", i)), Use::Step(dir, _)) => self.step_variant(settings, i, dir),
                _ => Task::none(),
            },
        }
    }

    fn update(&mut self, settings: &mut Settings, msg: Msg, _ctx: &Ctx) -> Task<Msg> {
        match msg {
            Msg::Reload(m) => self.reload.update(settings, m).map(Msg::Reload),
            Msg::Loaded(names) => {
                self.loaded = names;
                Task::none()
            }
        }
    }

    fn shown(&mut self, _settings: &mut Settings, _ctx: &Ctx) -> Task<Msg> {
        self.error = None;
        if self.rules.layouts.is_empty()
            && let Some(path) = xkb::find()
        {
            self.rules = xkb::load(&path);
        }
        Task::perform(loaded_layouts(), Msg::Loaded)
    }
}

/// The names of the layouts hecate has loaded.
async fn loaded_layouts() -> Vec<String> {
    use crate::ipc::compositor::request;
    crate::services::hub::runtime()
        .spawn(async {
            match request(hecate_ipc::Request::KeyboardLayouts).await {
                Ok(hecate_ipc::Payload::KeyboardLayouts(k)) => k.names,
                _ => Vec::new(),
            }
        })
        .await
        .unwrap_or_default()
}

#[cfg(test)]
#[path = "keyboard/tests.rs"]
mod tests;
