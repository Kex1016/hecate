//! The settings pages as data: what the removed QML settings app
//! (`modules/ii/settings/pages/*.qml`) wrote as `SetToggle`, `SetChoice`, `SetNumber` and the
//! rest. Every row names the config key it writes (`key:`) or the compositor key
//! (`hecateKey:`), spelled as in the QML so the same file and the same keys change. The tests
//! check that every config key exists in the schema's defaults and that the names and keys
//! match the QML pages, frozen in `fixtures/qml-rows.tsv` when that app was deleted.

use haiiro_iced::Ink;

use super::network::LeyPage;
use serde_json::{Value, json};

/// Where a row's value lives.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Src {
    /// A dotted key under the shell's config file (`SetRow.key`).
    Config(&'static str),
    /// A compositor key in `~/.config/hecate/shell.json` (`SetRow.hecateKey`) and its fallback.
    Hecate(&'static str, Fb),
    /// Not stored by the row itself (the page handles it).
    Own,
}

/// The fallback a `hecateKey` row shows when neither the edits nor hecate's config have it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Fb {
    Bool(bool),
    Int(i64),
    Float(f64),
    Str(&'static str),
}

impl Fb {
    pub fn value(self) -> Value {
        match self {
            Fb::Bool(b) => json!(b),
            Fb::Int(i) => json!(i),
            Fb::Float(f) => json!(f),
            Fb::Str(s) => json!(s),
        }
    }
}

/// What a choice's values are.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Values {
    Str(&'static [&'static str]),
    /// `values: [false, true]`.
    Bool,
}

impl Values {
    pub fn len(self) -> usize {
        match self {
            Values::Str(v) => v.len(),
            Values::Bool => 2,
        }
    }

    pub fn is_empty(self) -> bool {
        self.len() == 0
    }

    pub fn get(self, i: usize) -> Option<Value> {
        match self {
            Values::Str(v) => v.get(i).map(|s| json!(s)),
            Values::Bool => (i < 2).then(|| json!(i == 1)),
        }
    }

    pub fn index(self, v: &Value) -> usize {
        (0..self.len())
            .find(|&i| self.get(i).as_ref() == Some(v))
            .unwrap_or(0)
    }
}

/// A condition on the config for `enabled:`, all of a row's must hold.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum When {
    /// The config key is true.
    On(&'static str),
    /// The config key is false.
    Off(&'static str),
    /// The config key equals this string.
    Is(&'static str, &'static str),
    /// The config key is another string.
    Not(&'static str, &'static str),
    /// Only on a CakeOS install.
    Cakeos,
    /// Only when the Apple ID is known (its own or a calendar's).
    AppleId,
}

/// A stepped number (`SetNumber`).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Num {
    pub from: f64,
    pub to: f64,
    pub step: f64,
    pub divisor: f64,
    pub suffix: &'static str,
    /// Shown instead of the number at `from`.
    pub zero: &'static str,
}

impl Num {
    pub const fn new(from: f64, to: f64) -> Num {
        Num {
            from,
            to,
            step: 1.0,
            divisor: 1.0,
            suffix: "",
            zero: "",
        }
    }
    pub const fn step(mut self, step: f64) -> Num {
        self.step = step;
        self
    }
    pub const fn div(mut self, divisor: f64) -> Num {
        self.divisor = divisor;
        self
    }
    pub const fn unit(mut self, suffix: &'static str) -> Num {
        self.suffix = suffix;
        self
    }
    pub const fn zero(mut self, words: &'static str) -> Num {
        self.zero = words;
        self
    }
}

/// What a read-only row says (`SetInfo`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Info {
    Host,
    Os,
    Kernel,
    Cpu,
    Gpu,
    Memory,
    Packages,
    Installed,
    Branch,
    Revision,
    /// What the replay buffer would hold in memory at the page's settings.
    ReplayMemory,
}

/// What a button row does.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Act {
    /// Close the dashboard and open the wallpaper picker.
    Wallpapers,
    /// `[photos, drive]`: icloudpd or rclone in a terminal.
    AppleSignIn,
    /// Close the dashboard and open the CakeOS updater.
    Updater,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Kind {
    Toggle {
        on: &'static str,
        off: &'static str,
        inverted: bool,
    },
    Choice {
        values: Values,
        labels: &'static [&'static str],
    },
    Number(Num),
    Text {
        placeholder: &'static str,
        columns: usize,
        secret: bool,
    },
    Buttons {
        buttons: &'static [(&'static str, Ink)],
        act: Act,
    },
    Info(Info),
    /// The mode, scale... of one display come from the output list, not from here.
    Aliases,
    /// The `new alias` field.
    NewAlias,
    /// `race` or `class` of the character sheet.
    Profile {
        class: bool,
    },
    /// The monitor desktop widgets stay on.
    WidgetsMonitor,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Row {
    pub name: &'static str,
    pub desc: &'static str,
    pub src: Src,
    pub kind: Kind,
    pub when: &'static [When],
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Item {
    Section(&'static str),
    Note { text: &'static str, narrator: bool },
    Row(Row),
}

const fn row(name: &'static str, src: Src, kind: Kind) -> Item {
    Item::Row(Row {
        name,
        desc: "",
        src,
        kind,
        when: &[],
    })
}

impl Item {
    pub const fn desc(mut self, desc: &'static str) -> Item {
        if let Item::Row(r) = &mut self {
            r.desc = desc;
        }
        self
    }
    pub const fn when(mut self, when: &'static [When]) -> Item {
        if let Item::Row(r) = &mut self {
            r.when = when;
        }
        self
    }
}

pub const fn section(text: &'static str) -> Item {
    Item::Section(text)
}
pub const fn note(text: &'static str) -> Item {
    Item::Note {
        text,
        narrator: false,
    }
}
pub const fn narrator(text: &'static str) -> Item {
    Item::Note { text, narrator: true }
}
pub const fn toggle(name: &'static str, key: &'static str) -> Item {
    row(
        name,
        Src::Config(key),
        Kind::Toggle {
            on: "on",
            off: "off",
            inverted: false,
        },
    )
}
pub const fn htoggle(name: &'static str, key: &'static str, fb: bool) -> Item {
    row(
        name,
        Src::Hecate(key, Fb::Bool(fb)),
        Kind::Toggle {
            on: "on",
            off: "off",
            inverted: false,
        },
    )
}
pub const fn choice(name: &'static str, key: &'static str, values: &'static [&'static str]) -> Item {
    row(
        name,
        Src::Config(key),
        Kind::Choice {
            values: Values::Str(values),
            labels: values,
        },
    )
}
pub const fn choice_l(
    name: &'static str,
    key: &'static str,
    values: &'static [&'static str],
    labels: &'static [&'static str],
) -> Item {
    row(
        name,
        Src::Config(key),
        Kind::Choice {
            values: Values::Str(values),
            labels,
        },
    )
}
pub const fn hchoice(
    name: &'static str,
    key: &'static str,
    fb: &'static str,
    values: &'static [&'static str],
) -> Item {
    row(
        name,
        Src::Hecate(key, Fb::Str(fb)),
        Kind::Choice {
            values: Values::Str(values),
            labels: values,
        },
    )
}
pub const fn hchoice_l(
    name: &'static str,
    key: &'static str,
    fb: &'static str,
    values: &'static [&'static str],
    labels: &'static [&'static str],
) -> Item {
    row(
        name,
        Src::Hecate(key, Fb::Str(fb)),
        Kind::Choice {
            values: Values::Str(values),
            labels,
        },
    )
}
pub const fn number(name: &'static str, key: &'static str, n: Num) -> Item {
    row(name, Src::Config(key), Kind::Number(n))
}
pub const fn hnumber(name: &'static str, key: &'static str, fb: Fb, n: Num) -> Item {
    row(name, Src::Hecate(key, fb), Kind::Number(n))
}
pub const fn text(name: &'static str, key: &'static str, placeholder: &'static str, columns: usize) -> Item {
    row(
        name,
        Src::Config(key),
        Kind::Text {
            placeholder,
            columns,
            secret: false,
        },
    )
}
pub const fn secret(name: &'static str, key: &'static str, columns: usize) -> Item {
    row(
        name,
        Src::Config(key),
        Kind::Text {
            placeholder: "",
            columns,
            secret: true,
        },
    )
}
pub const fn info(name: &'static str, what: Info) -> Item {
    row(name, Src::Own, Kind::Info(what))
}
pub const fn buttons(name: &'static str, buttons: &'static [(&'static str, Ink)], act: Act) -> Item {
    row(name, Src::Own, Kind::Buttons { buttons, act })
}

/// How a page's body is built.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Body {
    /// Two columns of rows.
    Columns([&'static [Item]; 2]),
    /// One column per screen hecate reports.
    Displays,
    /// Calendar accounts.
    Calendars,
    /// Settings › gamepad (its own module: binds, picks, the tester).
    Gamepad,
    /// Settings › shortcuts: what programs got through the GlobalShortcuts portal.
    Shortcuts,
    /// Ley: Settings › network's pages and Settings › bluetooth (their own module).
    Ley(super::network::LeyPage),
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Page {
    pub id: &'static str,
    pub group: Group,
    pub keywords: &'static str,
    /// What the window's footer says is saved where.
    pub note: &'static str,
    pub body: Body,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Group {
    Shell,
    Hecate,
    End,
}

pub const CONFIG_NOTE: &str = "saved to ~/.config/illogical-impulse/config.json";
pub const HECATE_NOTE: &str = "saved to ~/.config/hecate/shell.toml";

const PCT: Num = Num::new(50.0, 100.0).step(5.0).unit("%");
const MINUTES: Num = Num::new(0.0, 240.0).div(60.0).unit("m").zero("never");

const GENERAL: [&[Item]; 2] = [
    &[
        section("you"),
        text("name", "profile.displayName", "", 24).desc("What the dashboard and the narrator call you."),
        section("night light"),
        toggle("automatic", "light.night.automatic").desc("Warm the screens between the two times below."),
        text("from", "light.night.from", "", 6).when(&[When::On("light.night.automatic")]),
        text("to", "light.night.to", "", 6).when(&[When::On("light.night.automatic")]),
        number(
            "warmth",
            "light.night.colorTemperature",
            Num::new(1000.0, 6500.0).step(250.0).unit("K"),
        ),
    ],
    &[
        section("battery"),
        number("low", "battery.low", Num::new(5.0, 50.0).unit("%")).desc("A warning at this charge."),
        number("critical", "battery.critical", Num::new(1.0, 25.0).unit("%")),
        toggle("suspend when critical", "battery.automaticSuspend"),
        toggle("battery sounds", "sounds.battery"),
        section("audio"),
        toggle("volume protection", "audio.protection.enable").desc("Holds back sudden jumps in volume."),
        number(
            "loudest",
            "audio.protection.maxAllowed",
            Num::new(10.0, 100.0).step(5.0).unit("%"),
        )
        .when(&[When::On("audio.protection.enable")]),
    ],
];

const BAR: [&[Item]; 2] = [
    &[
        section("visibility"),
        toggle("hide when not in use", "bar.autoHide.enable")
            .desc("The bar slides away and comes back at the top edge. Mod+J hides and shows it either way."),
        toggle(
            "show while holding super",
            "bar.autoHide.showWhenPressingSuper.enable",
        )
        .when(&[When::On("bar.autoHide.enable")]),
        section("workspaces"),
        number("shown", "bar.workspaces.shown", Num::new(1.0, 20.0)),
        number(
            "names after holding super",
            "bar.workspaces.showNumberDelay",
            Num::new(0.0, 1000.0).step(50.0).unit("ms"),
        )
        .desc("Holding Super names each workspace by its top app after this long."),
    ],
    &[
        section("warnings"),
        number("cpu", "bar.resources.cpuWarningThreshold", PCT)
            .desc("The bar's meters turn love above these."),
        number("memory", "bar.resources.memoryWarningThreshold", PCT),
        number("swap", "bar.resources.swapWarningThreshold", PCT),
        section("tray"),
        toggle("monochrome icons", "tray.monochromeIcons"),
        toggle("hide passive items", "tray.filterPassive")
            .desc("Apps that only sit there idle stay out of the tray."),
    ],
];

const WALLPAPER: &[When] = &[When::Is("background.mode", "wallpaper")];
const CLOCK_ON: &[When] = &[When::Not("background.clock.style", "none")];

const DESKTOP: [&[Item]; 2] = [
    &[
        section("background"),
        choice("background", "background.mode", &["blobs", "wallpaper"]).desc(
            "Blobs: the live simulation, the default. Wallpaper: your own images, and a wallpapers tab appears here.",
        ),
        toggle("dither to haiiro", "background.dither")
            .desc("Wallpaper only. Two palette tones, Bayer, 2× pixels.")
            .when(WALLPAPER),
        toggle("per-monitor images", "background.perMonitor")
            .desc("Wallpaper only.")
            .when(WALLPAPER),
        buttons("pick wallpapers", &[("open picker", Ink::C1)], Act::Wallpapers)
            .desc("Wallpaper only. Also Mod+Ctrl+T.")
            .when(WALLPAPER),
        section("desktop clock"),
        choice("style", "background.clock.style", &["display", "vga", "none"])
            .desc("display: Jacquard 24 at 150px. vga: the bitmap face at 32px."),
        toggle("narration line", "background.clock.narration")
            .desc("The rose sentence under the clock (weather, battery, what's next).")
            .when(CLOCK_ON),
        choice_l(
            "corner",
            "background.clock.corner",
            &["bottomLeft", "bottomRight", "centre"],
            &["bottom left", "bottom right", "centre"],
        )
        .when(CLOCK_ON),
    ],
    &[
        section("lock screen"),
        toggle("lock on startup", "lock.launchOnStartup"),
        toggle("media controls", "lock.showMedia"),
        choice("show notifications", "lock.notifications", &["none", "count", "all"]),
        section("notifications"),
        number(
            "toast timeout",
            "notifications.timeout",
            Num::new(1.0, 30.0).div(1000.0).unit("s"),
        ),
        toggle("silent in fullscreen", "notifications.silentInFullscreen"),
        toggle("sounds", "notifications.sounds"),
        section("time"),
        choice_l("clock", "time.format", &["hh:mm", "h:mm ap"], &["24h", "12h"]),
        toggle("seconds in the bar", "time.secondPrecision"),
        section("desktop widgets"),
        choice_l(
            "widget style",
            "background.widgets.form",
            &["free", "window"],
            &["free", "windows"],
        )
        .desc("Free: straight on the background, no window. Windows: each in its terminal window. Right-click a widget's label to change just that one."),
        choice_l(
            "show on",
            "background.widgets.screens",
            &["all", "one"],
            &["every monitor", "one monitor"],
        )
        .desc("Where the desktop widgets and their right-click menu are."),
        row("monitor", Src::Own, Kind::WidgetsMonitor)
            .desc("One monitor only. Unplugged, they move to the first one until it is back.")
            .when(&[When::Is("background.widgets.screens", "one")]),
        row("race", Src::Own, Kind::Profile { class: false })
            .desc("The character sheet's first line of flavour."),
        row("class", Src::Own, Kind::Profile { class: true }).desc("And its second."),
        text("repos folder", "repos.path", "~/src", 24)
            .desc("The repos widget lists the git checkouts in here."),
        toggle("fetch repos", "repos.fetch")
            .desc("git fetch them in the background, so ahead/behind is current."),
    ],
];

const PANELS: [&[Item]; 2] = [
    &[
        section("launcher"),
        note(
            "Your own names for apps. Typing an alias exactly puts its app first, and the row says which alias matched (yazi · files).",
        ),
        row("", Src::Own, Kind::Aliases),
        row("new alias", Src::Own, Kind::NewAlias).desc("alias = app, then enter: files = yazi"),
        section("search"),
        text("web search", "search.engineBaseUrl", "", 30).desc("The query goes after this address."),
        toggle("sloppy matching", "search.sloppy")
            .desc("Scores by edit distance instead of fuzzy order. Finds typos, and odd things."),
        text("translate to", "language.translator.targetLanguage", "", 10)
            .desc("The tr prefix and Mod+Shift+T. auto follows your locale."),
    ],
    &[
        section("osd"),
        number(
            "osd timeout",
            "osd.timeout",
            Num::new(0.5, 5.0).step(0.5).div(1000.0).unit("s"),
        ),
        section("screenshots"),
        text("save shots to", "screenSnip.savePath", "clipboard only", 30)
            .desc("Empty: only copy them to the clipboard."),
        toggle("annotate with satty", "regionSelector.annotation.useSatty"),
        toggle("snap to windows", "regionSelector.targetRegions.windows"),
    ],
];

/// Settings › recording: Memento's settings (board `Recording`).
const RECORDING: [&[Item]; 2] = [
    &[
        text("save to", "screenRecord.savePath", "~/videos/recordings", 30)
            .desc("Clips from the replay buffer go to the clips folder beside it."),
        text("clips to", "screenRecord.clipsPath", "~/videos/clips", 30),
        choice("container", "screenRecord.container", &["mp4", "mkv"])
            .desc("mp4 plays everywhere; mkv survives a crash mid-recording."),
        choice_l(
            "codec",
            "screenRecord.codec",
            &["h264", "h265", "av1"],
            &["h.264", "h.265", "av1"],
        )
        .desc("Encoded by the GPU through VA-API; h.264 with x264 on the CPU if the GPU can't."),
        choice(
            "quality",
            "screenRecord.quality",
            &["small", "balanced", "high", "lossless"],
        ),
        number(
            "frame rate",
            "screenRecord.frameRate",
            Num::new(10.0, 240.0).step(5.0),
        )
        .desc("The screen's own rate, capped here."),
        row(
            "pointer",
            Src::Config("screenRecord.pointer"),
            Kind::Toggle {
                on: "shown",
                off: "hidden",
                inverted: false,
            },
        ),
    ],
    &[
        section("sound"),
        toggle("what you hear", "screenRecord.systemAudio").desc("The default output."),
        toggle("microphone", "screenRecord.microphone")
            .desc("The default input. Recorded as its own track in mkv."),
        section("replay buffer"),
        toggle("keep the last moments", "screenRecord.replay.enable")
            .desc("Always recording into memory; the record key saves it as a clip."),
        number(
            "length",
            "screenRecord.replay.seconds",
            Num::new(5.0, 600.0).step(5.0).unit(" s"),
        )
        .desc("From 5 s to 10 min."),
        info("memory", Info::ReplayMemory),
    ],
];

const SERVICES: [&[Item]; 2] = [
    &[
        section("claude"),
        toggle("claude", "claude.enable").desc(
            "Opt-in. Nothing is installed or sent until this is on, and it runs on your own Claude Code login.",
        ),
        toggle("sessions", "claude.bridge.enable")
            .desc("Claude Code sessions report here through their hooks, so you can answer them from the desktop.")
            .when(&[When::On("claude.enable")]),
        toggle("requests in notifications", "claude.bridge.notifications")
            .desc("Each permission request also goes to the notification list.")
            .when(&[When::On("claude.enable"), When::On("claude.bridge.enable")]),
        section("apple"),
        text("apple id", "apple.appleId", "you@icloud.com", 24)
            .desc("Empty: the first iCloud account in your calendars."),
        toggle("airpods", "apple.airpods.enable")
            .desc("Battery and noise control in the bar and the quick panel, through librepods."),
        toggle("pause when one comes out", "apple.airpods.pauseOnRemove")
            .when(&[When::On("apple.airpods.enable")]),
        toggle("icloud drive", "apple.drive.enable")
            .desc("Mounted at login with rclone. Not available with Advanced Data Protection."),
        text("mount at", "apple.drive.path", "", 20).when(&[When::On("apple.drive.enable")]),
        buttons(
            "sign in",
            &[("photos", Ink::C3), ("drive", Ink::C3)],
            Act::AppleSignIn,
        )
        .desc("Opens a terminal for the password and the two-factor code.")
        .when(&[When::AppleId]),
        number(
            "next album photo every",
            "apple.photos.rotate",
            Num::new(5.0, 1440.0).step(5.0).unit("m"),
        ),
        number(
            "fetch the album every",
            "apple.photos.syncHours",
            Num::new(1.0, 48.0).unit("h"),
        ),
        toggle("cider", "apple.cider.enable").desc(
            "Library, lyrics and the queue from Cider's local RPC server, while Cider plays.",
        ),
        secret("cider token", "apple.cider.token", 20)
            .desc("Cider's RPC token (Settings, Connectivity). Empty: the keyring's.")
            .when(&[When::On("apple.cider.enable")]),
        section("weather"),
        toggle("weather", "bar.weather.enable")
            .desc("The clock's hover, the dashboard and the weather widget."),
        toggle("use my location", "bar.weather.enableGPS").when(&[When::On("bar.weather.enable")]),
        text("city", "bar.weather.city", "", 20)
            .desc("When the location is off.")
            .when(&[When::On("bar.weather.enable"), When::Off("bar.weather.enableGPS")]),
        row(
            "units",
            Src::Config("bar.weather.useUSCS"),
            Kind::Choice {
                values: Values::Bool,
                labels: &["metric", "imperial"],
            },
        )
        .when(&[When::On("bar.weather.enable")]),
        number(
            "refresh every",
            "bar.weather.fetchInterval",
            Num::new(5.0, 120.0).step(5.0).unit("m"),
        )
        .when(&[When::On("bar.weather.enable")]),
    ],
    &[
        section("updates"),
        toggle("check for updates", "updates.enableCheck"),
        number(
            "check every",
            "updates.checkInterval",
            Num::new(30.0, 1440.0).step(30.0).unit("m"),
        )
        .when(&[When::On("updates.enableCheck")]),
        section("other daemons"),
        toggle(
            "stop other notification daemons",
            "conflictKiller.autoKillNotificationDaemons",
        )
        .desc("So toasts only come from the shell."),
        toggle("stop other trays", "conflictKiller.autoKillTrays"),
    ],
];

const WINDOWS: [&[Item]; 2] = [
    &[
        section("windows"),
        hnumber("gaps", "general.gaps", Fb::Int(0), Num::new(0.0, 64.0).unit("px"))
            .desc("Between windows when snapping and maximising."),
        hchoice_l(
            "new windows open",
            "placement.policy",
            "center",
            &["center", "cursor", "cascade", "automatic"],
            &["centre", "cursor", "cascade", "auto"],
        ),
        hchoice_l(
            "title bars",
            "general.decorations",
            "server",
            &["server", "client"],
            &["hecate", "app"],
        )
        .desc("hecate: the pine frame with the window's label, no title bar. app: the app draws its own."),
    ],
    &[
        section("snapping"),
        htoggle("drag to the top to maximise", "snapping.top_maximize", true),
        hnumber(
            "snap distance",
            "snapping.range.inner",
            Fb::Int(10),
            Num::new(0.0, 64.0).unit("px"),
        ),
        hnumber(
            "screen edge resistance",
            "resistance.screen_edge",
            Fb::Int(20),
            Num::new(0.0, 100.0).step(5.0).unit("px"),
        ),
        note(
            "Frames are haiiro's: 5px double pine, square, with the window's label. They come from the Home Manager module, not from here.",
        ),
    ],
];

const FOCUS: [&[Item]; 2] = [
    &[
        section("focus"),
        htoggle("focus follows the mouse", "focus.follow_mouse", false),
        htoggle("raise windows when focused", "focus.raise_on_focus", true),
    ],
    &[
        section("activation"),
        hchoice(
            "apps may take focus",
            "focus.steal",
            "smart",
            &["never", "smart", "always"],
        )
        .desc("smart: only when the request carries an activation token, like a link you just clicked."),
    ],
];

const EFFECTS: [&[Item]; 2] = [
    &[
        section("motion"),
        toggle("reduced motion", "motion.reduced").desc(
            "Every transition is a cut and the background holds one still frame. Game Mode does the same while it is on.",
        ),
        note("Windows and panels pixelate in and out, and frames snap from colour to colour. That is haiiro's motion, set in the Home Manager module rather than here."),
    ],
    &[
        section("fullscreen"),
        hchoice(
            "tearing",
            "gaming.allow_tearing",
            "fullscreen",
            &["never", "fullscreen", "always"],
        )
        .desc("Lets games skip waiting for the next frame. fullscreen: only for fullscreen windows that ask."),
        htoggle("direct scanout", "gaming.direct_scanout", true)
            .desc("A fullscreen window goes straight to the screen, skipping composition."),
        htoggle(
            "fullscreen keeps the screen awake",
            "gaming.fullscreen_inhibits_idle",
            true,
        ),
    ],
];

const MOUSE: [&[Item]; 2] = [
    &[
        section("pointer"),
        hchoice(
            "acceleration",
            "input.type:pointer.accel_profile",
            "adaptive",
            &["flat", "adaptive"],
        ),
        hnumber(
            "speed",
            "input.type:pointer.pointer_speed",
            Fb::Int(0),
            Num::new(-1.0, 1.0).step(0.1),
        )
        .desc("-1 is slowest, 1 fastest."),
    ],
    &[
        section("scrolling"),
        htoggle("natural scrolling", "input.type:pointer.natural_scroll", false)
            .desc("Content follows your fingers, as on a phone."),
    ],
];

const IDLE: [&[Item]; 2] = [
    &[
        section("idle"),
        number("lock the screen after", "hyprland.idle.lock", MINUTES).desc(
            "Apps that keep the screen awake (videos, games) and the keep-awake toggle hold these off.",
        ),
        number("turn the screens off after", "hyprland.idle.screenOff", MINUTES),
        number(
            "sleep after",
            "hyprland.idle.suspend",
            Num::new(0.0, 720.0).step(15.0).div(60.0).unit("m").zero("never"),
        ),
    ],
    &[
        section("lock"),
        toggle("unlock the keyring", "lock.security.unlockKeyring")
            .desc("Your password at the lock screen also opens the keyring."),
        toggle("password to power off", "lock.security.requirePasswordToPower")
            .desc("The lock screen's power buttons ask first."),
    ],
];

const LOGIN: [&[Item]; 2] = [
    &[
        section("login screen"),
        toggle("share with the login screen", "greeter.share")
            .desc("hecate-greetd always shows the blobs. Your keyboard and monitor layout can come along."),
        toggle("monitor layout", "greeter.displays").when(&[When::On("greeter.share")]),
        toggle("keyboard and mouse", "greeter.input").when(&[When::On("greeter.share")]),
    ],
    &[
        section("status line"),
        toggle("status line", "greeter.showStatusText").desc("The line under the clock."),
        text("status text", "greeter.statusText", "Locked", 24)
            .desc("Empty: Locked, like the lock screen.")
            .when(&[When::On("greeter.showStatusText")]),
    ],
];

/// Settings › about's CakeOS section (branch, revision, updates): hidden off CakeOS.
pub const CAKEOS_SECTION: &str = "cakeos";

const ABOUT: [&[Item]; 2] = [
    &[
        section("this machine"),
        info("host", Info::Host),
        info("os", Info::Os),
        info("kernel", Info::Kernel),
        info("cpu", Info::Cpu),
        info("gpu", Info::Gpu),
        info("memory", Info::Memory),
        info("packages", Info::Packages),
        info("installed", Info::Installed),
    ],
    &[
        section(CAKEOS_SECTION),
        info("branch", Info::Branch),
        info("installed", Info::Revision),
        buttons("updates", &[("check", Ink::C1)], Act::Updater).when(&[When::Cakeos]),
        section("shell"),
        narrator(
            "You are running hecate's shell, dressed in haiiro: Rosé Pine, the IBM VGA face and square corners. There is no theme page, because there is only one theme.",
        ),
    ],
];

const fn page(id: &'static str, group: Group, keywords: &'static str, body: Body) -> Page {
    Page {
        id,
        group,
        keywords,
        note: match group {
            Group::Hecate => HECATE_NOTE,
            _ => CONFIG_NOTE,
        },
        body,
    }
}

/// Every page in rail order: the shell's own, then hecate's (only under hecate), then about.
pub const PAGES: &[Page] = &[
    page(
        "general",
        Group::Shell,
        "name night light battery volume",
        Body::Columns(GENERAL),
    ),
    page("bar", Group::Shell, "", Body::Columns(BAR)),
    page(
        "desktop",
        Group::Shell,
        "wallpaper background blobs clock lock notifications time widgets monitor",
        Body::Columns(DESKTOP),
    ),
    page(
        "panels",
        Group::Shell,
        "launcher alias search translate osd screenshot",
        Body::Columns(PANELS),
    ),
    Page {
        note: "accounts in ~/.config/hecate/calendars.toml · secrets in the keyring",
        ..page(
            "calendars",
            Group::Shell,
            "icloud caldav ics webcal reminders events",
            Body::Calendars,
        )
    },
    Page {
        note: "Memento's settings, saved to ~/.config/illogical-impulse/config.json",
        ..page(
            "recording",
            Group::Shell,
            "memento record video screen capture replay buffer clip codec h264 h265 av1 mp4 mkv",
            Body::Columns(RECORDING),
        )
    },
    page(
        "services",
        Group::Shell,
        "claude weather updates music",
        Body::Columns(SERVICES),
    ),
    page(
        "gamepad",
        Group::Shell,
        "controller pad xbox binds chord remap shell menu square steam rumble dead zone tester",
        Body::Gamepad,
    ),
    Page {
        note: "kept by NetworkManager · secrets readable by root only",
        ..page(
            "wi-fi",
            Group::Shell,
            "network wifi wireless password hidden share qr code enterprise eduroam 802.1x",
            Body::Ley(LeyPage::Wifi),
        )
    },
    Page {
        note: "kept by NetworkManager",
        ..page(
            "ethernet",
            Group::Shell,
            "network wired cable lan",
            Body::Ley(LeyPage::Ethernet),
        )
    },
    Page {
        note: "tailscale through tailscaled · the rest through NetworkManager",
        ..page(
            "vpn",
            Group::Shell,
            "network tailscale wireguard openvpn exit node tunnel import",
            Body::Ley(LeyPage::Vpn),
        )
    },
    Page {
        note: "kept by NetworkManager",
        ..page(
            "saved",
            Group::Shell,
            "network connections profiles dns ip address proxy metered mac",
            Body::Ley(LeyPage::Saved),
        )
    },
    Page {
        note: "pairing questions show as shell dialogs, with settings closed too",
        ..page(
            "bluetooth",
            Group::Shell,
            "devices pair headphones airpods keyboard mouse gamepad trust",
            Body::Ley(LeyPage::Bluetooth),
        )
    },
    Page {
        note: "kept by Crossroads in ~/.local/state/hecate-crossroads/shortcuts.json",
        ..page(
            "shortcuts",
            Group::Hecate,
            "global shortcuts portal keys push to talk programs apps background",
            Body::Shortcuts,
        )
    },
    page(
        "windows",
        Group::Hecate,
        "gaps placement decorations snapping",
        Body::Columns(WINDOWS),
    ),
    page("focus", Group::Hecate, "", Body::Columns(FOCUS)),
    Page {
        note: "saved to ~/.config/hecate/shell.toml and config.json",
        ..page(
            "effects",
            Group::Hecate,
            "motion animations tearing scanout",
            Body::Columns(EFFECTS),
        )
    },
    Page {
        note: "kept per desk in ~/.local/state/hecate/outputs.toml",
        ..page(
            "displays",
            Group::Hecate,
            "monitor screen resolution refresh scale rotation vrr mirror orrery",
            Body::Displays,
        )
    },
    page(
        "mouse",
        Group::Hecate,
        "pointer touchpad acceleration scroll",
        Body::Columns(MOUSE),
    ),
    Page {
        note: CONFIG_NOTE,
        ..page(
            "idle",
            Group::Hecate,
            "lock screen off suspend",
            Body::Columns(IDLE),
        )
    },
    Page {
        note: CONFIG_NOTE,
        ..page(
            "login screen",
            Group::Hecate,
            "greeter greetd",
            Body::Columns(LOGIN),
        )
    },
    page(
        "about",
        Group::End,
        "system version cakeos updates",
        Body::Columns(ABOUT),
    ),
];

/// The pages the rail shows: hecate's only when the compositor is hecate.
pub fn pages(hecate: bool) -> Vec<&'static Page> {
    PAGES
        .iter()
        .filter(|p| hecate || p.group != Group::Hecate)
        .collect()
}

/// The pages under Settings › network (the rail draws "network" over them).
pub fn is_network(page: &Page) -> bool {
    matches!(page.body, Body::Ley(l) if l != LeyPage::Bluetooth)
}

pub fn page_by_id(id: &str) -> Option<&'static Page> {
    PAGES.iter().find(|p| p.id == id)
}

/// Every settable row of a page's fixed columns, with the section it sits under.
pub fn rows_of(page: &Page) -> Vec<(&'static str, Row)> {
    let mut out = Vec::new();
    if let Body::Columns(cols) = page.body {
        for col in cols {
            let mut section = "";
            for item in col {
                match item {
                    Item::Section(s) => section = s,
                    Item::Row(r) => out.push((section, *r)),
                    Item::Note { .. } => {}
                }
            }
        }
    }
    out
}
