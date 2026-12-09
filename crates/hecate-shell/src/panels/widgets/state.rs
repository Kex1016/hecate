//! Which widgets sit on the desktop, in which form, and where (`services/DesktopWidgets.qml`).
//!
//! Placement is state, not config: `$XDG_STATE_HOME/quickshell/user/desktop-widgets.json`,
//! shared with the QML shell (its settings page still turns widgets on and off), so the file
//! is read as loose JSON and every key this doesn't know is written back as it was. Widgets
//! snap to an 8px grid and stay where they are dropped.

use std::path::PathBuf;

use serde_json::{Map, Value, json};

/// The grid widgets snap to.
pub const GRID: f32 = 8.;

/// A widget's two forms.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Form {
    /// Straight on the background, with a clearing under it (the default).
    Free,
    /// In a haiiro window.
    Window,
}

impl Form {
    pub fn parse(s: &str) -> Option<Form> {
        match s {
            "free" => Some(Form::Free),
            "window" => Some(Form::Window),
            _ => None,
        }
    }

    pub fn word(self) -> &'static str {
        match self {
            Form::Free => "free",
            Form::Window => "window",
        }
    }
}

/// What a catalog entry needs switched on to be offered.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Needs {
    Nothing,
    /// `claude.enable`.
    Claude,
}

/// One widget the desktop can show.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Entry {
    /// What the state file and the settings page call it.
    pub key: &'static str,
    pub name: &'static str,
    pub needs: Needs,
    /// Whether it has a free form (all of them do today).
    pub free: bool,
}

const fn e(key: &'static str, name: &'static str) -> Entry {
    Entry {
        key,
        name,
        needs: Needs::Nothing,
        free: true,
    }
}

const fn c(key: &'static str, name: &'static str) -> Entry {
    Entry {
        key,
        name,
        needs: Needs::Claude,
        free: true,
    }
}

/// The catalog, in `DesktopWidgets.catalog`'s order (the menu lists them so).
pub const CATALOG: &[Entry] = &[
    e("clock", "Display clock"),
    e("vgaClock", "Date"),
    e("sheet", "Character sheet"),
    e("sky", "Sky"),
    e("countdown", "Next event"),
    e("todo", "To-do"),
    e("timer", "Focus timer"),
    e("note", "Note"),
    e("narrator", "Narrator"),
    e("power", "Power"),
    e("weather", "Weather"),
    e("nowPlaying", "Now playing"),
    e("meters", "Meters"),
    e("network", "Network"),
    e("disks", "Disks"),
    e("repos", "Repos"),
    e("updates", "Updates"),
    e("airpods", "AirPods"),
    e("icloudDrive", "iCloud Drive"),
    e("lyrics", "Lyrics"),
    e("queue", "Up next"),
    e("applePhotos", "iCloud Photos"),
    c("claudeUsage", "Claude usage"),
    c("claudeSessions", "Claude sessions"),
    c("claudeBrief", "Brief"),
    c("claudeUpdates", "What changed"),
    c("claudeDigest", "Digest"),
    c("claudeSettings", "Ask about a setting"),
    c("claudeClipboard", "Explain the clipboard"),
];

pub fn entry(key: &str) -> Option<&'static Entry> {
    CATALOG.iter().find(|e| e.key == key)
}

/// Where a widget goes before it has been dropped anywhere.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Place {
    /// Where it was dropped.
    At(f32, f32),
    /// The FreeDesktop board (free form): each edge a fraction of the screen, measured from the
    /// side it names (`right`/`bottom` when set, else `left`/`top`).
    Board {
        left: f32,
        right: Option<f32>,
        top: f32,
        bottom: Option<f32>,
    },
    /// The Desktop-with-widgets board (window form): 80px in from the left or right at `y`, or
    /// centred `y` from the bottom (`y` negative).
    Left(f32),
    Right(f32),
    Bottom(f32),
    /// Not on either board: the middle, `n` steps of 16px along.
    Middle(usize),
}

const W: f32 = 1920.;
const H: f32 = 1080.;

/// The FreeDesktop board (`freeDefaults`).
fn free_default(key: &str) -> Option<Place> {
    let lt = |l: f32, t: f32| Place::Board {
        left: l / W,
        right: None,
        top: t / H,
        bottom: None,
    };
    let lb = |l: f32, b: f32| Place::Board {
        left: l / W,
        right: None,
        top: 0.,
        bottom: Some(b / H),
    };
    let rt = |r: f32, t: f32| Place::Board {
        left: 0.,
        right: Some(r / W),
        top: t / H,
        bottom: None,
    };
    let rb = |r: f32, b: f32| Place::Board {
        left: 0.,
        right: Some(r / W),
        top: 0.,
        bottom: Some(b / H),
    };
    Some(match key {
        "sheet" => lt(96., 140.),
        "sky" => lt(96., 360.),
        "clock" => lb(96., 96.),
        "weather" => lt(760., 130.),
        "countdown" => lt(1100., 150.),
        "network" => lt(760., 560.),
        "meters" => lb(760., 110.),
        "timer" => lt(1150., 520.),
        "todo" => rt(96., 140.),
        "nowPlaying" => rt(96., 470.),
        "repos" => rb(96., 110.),
        _ => return None,
    })
}

/// The free board's widgets are the ones on by default in the free style.
const FREE_DEFAULT_ON: &[&str] = &[
    "sheet",
    "sky",
    "clock",
    "weather",
    "countdown",
    "network",
    "meters",
    "timer",
    "todo",
    "nowPlaying",
    "repos",
];

/// The Desktop-with-widgets board (`defaults`).
fn window_default(key: &str) -> Option<Place> {
    Some(match key {
        "sheet" => Place::Left(104.),
        "sky" => Place::Left(344.),
        "countdown" => Place::Left(504.),
        "nowPlaying" => Place::Right(104.),
        "todo" => Place::Right(264.),
        "timer" => Place::Right(456.),
        "clock" => Place::Bottom(-372.),
        "narrator" => Place::Bottom(-112.),
        _ => return None,
    })
}

const WINDOW_DEFAULT_ON: &[&str] = &[
    "sheet",
    "sky",
    "countdown",
    "nowPlaying",
    "todo",
    "timer",
    "clock",
    "narrator",
];

pub fn snap(v: f32) -> f32 {
    (v / GRID).round() * GRID
}

/// Where a widget `w` by `h` goes on a screen `sw` by `sh`: snapped to the grid and kept on
/// the screen (`DesktopWidgets.position`).
pub fn resolve(place: Place, sw: f32, sh: f32, w: f32, h: f32) -> (f32, f32) {
    let (x, y) = match place {
        Place::At(x, y) => (x, y),
        Place::Board {
            left,
            right,
            top,
            bottom,
        } => (
            match right {
                Some(r) => sw - r * sw - w,
                None => left * sw,
            },
            match bottom {
                Some(b) => sh - b * sh - h,
                None => top * sh,
            },
        ),
        Place::Left(y) => (80., y),
        Place::Right(y) => (sw - 80. - w, y),
        Place::Bottom(y) => ((sw - w) / 2., sh + y),
        Place::Middle(n) => {
            let n = n as f32;
            ((sw - w) / 2. + n * 16. - 128., (sh - h) / 2. + n * 16. - 128.)
        }
    };
    (clamp(snap(x), sw - w), clamp(snap(y), sh - h))
}

fn clamp(v: f32, max: f32) -> f32 {
    v.min(max.max(0.)).max(0.)
}

/// The saved state, as loose JSON: `{ enabled: {key: bool}, pos: {key: {x, y, z}},
/// forms: {key: "free"|"window"}, hidden: [], profile: {race, klass} }`, plus whatever else
/// another version wrote.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Saved {
    pub root: Map<String, Value>,
}

impl Saved {
    pub fn parse(text: &str) -> Saved {
        match serde_json::from_str::<Value>(text) {
            Ok(Value::Object(root)) => Saved { root },
            Ok(_) | Err(_) => {
                if !text.trim().is_empty() {
                    tracing::warn!("widgets: the state file is not a JSON object, starting over");
                }
                Saved::default()
            }
        }
    }

    /// `JSON.stringify(st, null, 2)`.
    pub fn to_text(&self) -> String {
        serde_json::to_string_pretty(&Value::Object(self.root.clone())).unwrap_or_else(|_| "{}".into())
    }

    fn section(&self, name: &str) -> Option<&Map<String, Value>> {
        self.root.get(name).and_then(Value::as_object)
    }

    fn section_mut(&mut self, name: &str) -> &mut Map<String, Value> {
        let v = self.root.entry(name).or_insert_with(|| json!({}));
        if !v.is_object() {
            *v = json!({});
        }
        v.as_object_mut().expect("made an object above")
    }

    /// The style every widget follows unless pinned: `background.widgets.form`.
    pub fn form_of(&self, key: &str, style: Form) -> Form {
        self.section("forms")
            .and_then(|f| f.get(key))
            .and_then(Value::as_str)
            .and_then(Form::parse)
            .unwrap_or(style)
    }

    /// Pins one widget to a form; the style the desktop already uses clears the pin.
    pub fn set_form(&mut self, key: &str, form: Form, style: Form) {
        let forms = self.section_mut("forms");
        if form == style {
            forms.remove(key);
        } else {
            forms.insert(key.into(), json!(form.word()));
        }
    }

    pub fn is_enabled(&self, key: &str, style: Form, claude: bool) -> bool {
        let Some(entry) = entry(key) else {
            return false;
        };
        if entry.needs == Needs::Claude && !claude {
            return false;
        }
        match self
            .section("enabled")
            .and_then(|e| e.get(key))
            .and_then(Value::as_bool)
        {
            Some(on) => on,
            None => match style {
                Form::Free => FREE_DEFAULT_ON.contains(&key),
                Form::Window => WINDOW_DEFAULT_ON.contains(&key),
            },
        }
    }

    pub fn set_enabled(&mut self, key: &str, on: bool) {
        self.section_mut("enabled").insert(key.into(), json!(on));
    }

    /// The saved position, if it has been dropped somewhere.
    pub fn pos(&self, key: &str) -> Option<(f32, f32)> {
        let p = self.section("pos")?.get(key)?;
        Some((p.get("x")?.as_f64()? as f32, p.get("y")?.as_f64()? as f32))
    }

    pub fn z(&self, key: &str) -> i64 {
        self.section("pos")
            .and_then(|p| p.get(key))
            .and_then(|p| p.get("z"))
            .and_then(Value::as_i64)
            .unwrap_or(0)
    }

    pub fn set_pos(&mut self, key: &str, x: f32, y: f32, z: i64) {
        self.section_mut("pos")
            .insert(key.into(), json!({ "x": snap(x), "y": snap(y), "z": z }));
    }

    /// Where a widget goes in `form`: where it was dropped, else its board's place.
    pub fn place(&self, key: &str, form: Form) -> Place {
        if let Some((x, y)) = self.pos(key) {
            return Place::At(x, y);
        }
        let board = match form {
            Form::Free => free_default(key),
            Form::Window => window_default(key),
        };
        board.unwrap_or_else(|| Place::Middle(CATALOG.iter().position(|e| e.key == key).unwrap_or(0)))
    }

    /// The character sheet's flavour.
    pub fn klass(&self) -> String {
        self.section("profile")
            .and_then(|p| p.get("klass"))
            .and_then(Value::as_str)
            .unwrap_or("nix tinkerer")
            .to_owned()
    }

    pub fn race(&self) -> String {
        self.section("profile")
            .and_then(|p| p.get("race"))
            .and_then(Value::as_str)
            .unwrap_or("human")
            .to_owned()
    }

    /// The highest z any widget has, so a raised one goes above them all.
    pub fn top_z(&self) -> i64 {
        self.section("pos")
            .map(|p| {
                p.values()
                    .filter_map(|v| v.get("z").and_then(Value::as_i64))
                    .max()
                    .unwrap_or(0)
            })
            .unwrap_or(0)
    }
}

/// `$XDG_STATE_HOME/quickshell` (Quickshell's `StandardPaths.StateLocation`).
pub fn state_dir() -> PathBuf {
    std::env::var_os("XDG_STATE_HOME")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .unwrap_or_else(|| home().join(".local/state"))
        .join("quickshell")
}

pub fn home() -> PathBuf {
    PathBuf::from(std::env::var_os("HOME").unwrap_or_default())
}

pub fn state_file() -> PathBuf {
    state_dir().join("user/desktop-widgets.json")
}

/// The style from the config (`background.widgets.form`).
pub fn style(config: &crate::config::Config) -> Form {
    if config.background.widgets.form == "window" {
        Form::Window
    } else {
        Form::Free
    }
}

/// The one output the widgets are on, or `None` for every output. A chosen output that isn't
/// plugged in falls back to the first one.
pub fn widget_output<'a>(
    config: &crate::config::Config,
    outputs: impl IntoIterator<Item = &'a String> + Clone,
) -> Option<String> {
    let w = &config.background.widgets;
    if w.screens != "one" {
        return None;
    }
    if outputs.clone().into_iter().any(|o| *o == w.monitor) {
        return Some(w.monitor.clone());
    }
    Some(outputs.into_iter().next().cloned().unwrap_or_default())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_follow_the_style() {
        let s = Saved::default();
        assert!(s.is_enabled("weather", Form::Free, false));
        assert!(!s.is_enabled("weather", Form::Window, false));
        assert!(s.is_enabled("narrator", Form::Window, false));
        assert!(!s.is_enabled("narrator", Form::Free, false));
        assert!(!s.is_enabled("claudeUsage", Form::Free, false));
        assert!(!s.is_enabled("nope", Form::Free, true));
    }

    #[test]
    fn saved_keys_win_and_unknown_keys_survive() {
        let mut s = Saved::parse(r#"{"enabled":{"weather":false},"profile":{"race":"elf"},"later":[1]}"#);
        assert!(!s.is_enabled("weather", Form::Free, false));
        s.set_enabled("claudeUsage", true);
        assert!(!s.is_enabled("claudeUsage", Form::Free, false), "claude is off");
        assert!(s.is_enabled("claudeUsage", Form::Free, true));
        s.set_pos("todo", 13., 18., 4);
        assert_eq!(s.pos("todo"), Some((16., 16.)));
        assert_eq!(s.z("todo"), 4);
        let again = Saved::parse(&s.to_text());
        assert_eq!(again.race(), "elf");
        assert_eq!(again.root.get("later"), Some(&json!([1])));
        assert_eq!(again.klass(), "nix tinkerer");
    }

    #[test]
    fn a_pinned_form_clears_when_it_matches_the_style() {
        let mut s = Saved::default();
        s.set_form("sky", Form::Window, Form::Free);
        assert_eq!(s.form_of("sky", Form::Free), Form::Window);
        s.set_form("sky", Form::Free, Form::Free);
        assert_eq!(s.form_of("sky", Form::Free), Form::Free);
        assert!(s.root["forms"].as_object().unwrap().is_empty());
    }

    #[test]
    fn places_match_the_boards() {
        let s = Saved::default();
        // free: todo 96px from the right, 140 from the top on 1920x1080
        let p = s.place("todo", Form::Free);
        assert_eq!(resolve(p, 1920., 1080., 300., 200.), (1528., 144.));
        // other sizes keep the columns
        assert_eq!(resolve(p, 3840., 2160., 300., 200.), (3352., 280.));
        // the clock sits 96px off the bottom
        assert_eq!(
            resolve(s.place("clock", Form::Free), 1920., 1080., 400., 300.),
            (96., 688.)
        );
        // window: 80px in, and the clock centred from the bottom
        assert_eq!(
            resolve(s.place("todo", Form::Window), 1920., 1080., 380., 200.),
            (1464., 264.)
        );
        assert_eq!(
            resolve(s.place("clock", Form::Window), 1920., 1080., 400., 200.),
            (760., 712.)
        );
        // not on a board: the middle, stepped
        let n = CATALOG.iter().position(|e| e.key == "disks").unwrap();
        assert_eq!(s.place("disks", Form::Window), Place::Middle(n));
    }

    #[test]
    fn positions_stay_on_screen() {
        assert_eq!(
            resolve(Place::At(5000., -40.), 1920., 1080., 300., 100.),
            (1620., 0.)
        );
        // a widget wider than the screen sits at 0
        assert_eq!(resolve(Place::At(30., 30.), 200., 200., 300., 100.), (0., 32.));
    }

    #[test]
    fn top_z() {
        let s = Saved::parse(r#"{"pos":{"a":{"x":0,"y":0,"z":3},"b":{"x":0,"y":0,"z":9}}}"#);
        assert_eq!(s.top_z(), 9);
        assert_eq!(Saved::default().top_z(), 0);
    }
}
