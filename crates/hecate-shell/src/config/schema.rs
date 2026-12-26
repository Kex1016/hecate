//! The shell's settings: the same JSON file and the same keys as the QML shell's
//! `modules/common/Config.qml`, so a user's settings survive the switch.
//!
//! Every object keeps the keys it doesn't know in `extra`, so a write from the native shell
//! never drops a key the QML shell (or a newer native shell) still reads. The defaults here
//! are Config.qml's; `defaults_match_config_qml` in the tests checks them against the file.
//!
//! Keys Config.qml marks "Legacy" are not typed: they stay in `extra` until their module is
//! ported or deleted, so new code can't start reading them.

use serde::Deserialize;
use std::collections::BTreeMap;

use serde_json::{Map, Value};

/// Keys this version doesn't type, kept as they are.
pub type Extra = Map<String, Value>;

/// One object of the file: its keys with their defaults, and the ones it doesn't know. A
/// module that owns a section declares it with this.
macro_rules! section {
    (
        $(#[$meta:meta])*
        pub struct $name:ident {
            $(
                $(#[$fmeta:meta])*
                $field:ident : $ty:ty = $default:expr
            ),* $(,)?
        }
    ) => {
        $(#[$meta])*
        #[derive(
            Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize, schemars::JsonSchema,
        )]
        #[serde(default, rename_all = "camelCase")]
        pub struct $name {
            $(
                $(#[$fmeta])*
                pub $field: $ty,
            )*
            /// Keys this version doesn't know, written back unchanged.
            #[serde(flatten)]
            #[schemars(skip)]
            pub extra: $crate::config::schema::Extra,
        }

        impl Default for $name {
            fn default() -> Self {
                Self {
                    $( $field: $default, )*
                    extra: $crate::config::schema::Extra::new(),
                }
            }
        }
    };
}
pub(crate) use section;

fn s(v: &str) -> String {
    v.to_owned()
}

section! {
    /// The whole file (`~/.config/illogical-impulse/config.json`).
    pub struct Config {
        // ── general ──
        apps: Apps = Apps::default(),
        audio: Audio = Audio::default(),
        battery: Battery = Battery::default(),
        light: Light = Light::default(),
        /// Reduced motion: every transition is a cut and the background is one still frame.
        motion: Motion = Motion::default(),
        profile: Profile = Profile::default(),
        resources: Resources = Resources::default(),
        sounds: Sounds = Sounds::default(),
        time: Time = Time::default(),
        updates: Updates = Updates::default(),
        /// Hyprland's names; on hecate this is the shell's own idle rules.
        hyprland: Hyprland = Hyprland::default(),
        // ── bar ──
        bar: Bar = Bar::default(),
        tray: Tray = Tray::default(),
        // ── desktop ──
        background: Background = Background::default(),
        lock: Lock = Lock::default(),
        notifications: crate::panels::settings::notifications::Notifications =
            Default::default(),
        osd: Osd = Osd::default(),
        /// The wallpaper picker (wallpaper mode).
        wallpaper_selector: WallpaperSelector = WallpaperSelector::default(),
        // ── panels ──
        launcher: Launcher = Launcher::default(),
        search: Search = Search::default(),
        language: Language = Language::default(),
        media: Media = Media::default(),
        region_selector: RegionSelector = RegionSelector::default(),
        screen_record: ScreenRecord = ScreenRecord::default(),
        screen_snip: ScreenSnip = ScreenSnip::default(),
        // ── calendars ──
        calendars: Calendars = Calendars::default(),
        // ── services ──
        claude: Claude = Claude::default(),
        apple: Apple = Apple::default(),
        hacks: Hacks = Hacks::default(),
        repos: Repos = Repos::default(),
        // ── login screen ──
        greeter: Greeter = Greeter::default(),
        // ── gamepad ──
        gamepad: Gamepad = Gamepad::default(),
        // ── portal services (S1, S2) ──
        /// Reliquary: the clipboard history.
        clipboard: Clipboard = Clipboard::default(),
        /// Removable drives.
        mounts: Mounts = Mounts::default(),
        // ── sections declared by the modules that own them ──
        keyboard: crate::panels::settings::keyboard_page::Keyboard =
            Default::default(),
        pointer: crate::panels::settings::pointer::Pointer =
            Default::default(),
        keybinds: crate::panels::settings::keybinds::Keybinds =
            Default::default(),
        sound: crate::panels::settings::sound::Sound =
            Default::default(),
        default_apps: crate::panels::settings::defaults::DefaultApps =
            Default::default(),
        startup_apps: crate::panels::settings::startup::StartupApps =
            Default::default(),
        power: crate::panels::settings::power::Power =
            Default::default(),
        user: crate::panels::settings::user::User =
            Default::default(),
        region: crate::panels::settings::region::Region =
            Default::default(),
        privacy: crate::panels::settings::privacy::Privacy =
            Default::default(),
        accessibility: crate::panels::settings::accessibility::Accessibility =
            Default::default(),
        keys: crate::panels::keys::Config =
            Default::default(),
        window_list: crate::panels::windows::Config =
            Default::default(),
        capture_dots: crate::services::privacy::Config =
            Default::default(),
        schedule: crate::services::schedule::Config =
            Default::default(),
        health: crate::services::health::Config =
            Default::default(),
        sunset: crate::services::sunset::Config =
            Default::default(),
    }
}

section! {
    /// Reliquary's history (`clipboard`).
    pub struct Clipboard {
        /// Entries kept; pinned ones don't count.
        max: u32 = 200,
        /// Days an unpinned entry stays.
        days: u32 = 7,
        /// App ids (parts of them) whose copies are never kept; a list here replaces the
        /// built-in password managers.
        ignore: Vec<String> = crate::services::clipboard::default_ignore(),
        /// Enter in Reliquary also sends Ctrl+V to the window that had the focus.
        paste: bool = false,
        /// Whether what is copied is kept at all.
        keep: bool = true,
        /// Leave out what an app marks as secret, as password managers do.
        skip_secrets: bool = true,
        /// Forget what isn't pinned when the screen locks.
        forget_on_lock: bool = false,
    }
}

section! {
    /// Removable drives (`mounts`).
    pub struct Mounts {
        /// Volume UUIDs that are never mounted by themselves (any case).
        never: Vec<String> = Vec::new(),
    }
}

section! {
    pub struct Apps {
        bluetooth: String = s("kcmshell6 kcm_bluetooth"),
        change_password: String = s("kitty -1 --hold=yes fish -i -c 'passwd'"),
        network: String = s("kcmshell6 kcm_networkmanagement"),
        network_ethernet: String = s("kcmshell6 kcm_networkmanagement"),
        task_manager: String = s("plasma-systemmonitor --page-name Processes"),
        /// Run as root (after a password prompt) by the session menu's Boot Windows.
        boot_windows: String = s("~/.local/bin/boot-windows"),
        /// Runs terminal programs and `sudo` lines: the program and its options.
        #[serde(deserialize_with = "terminal")]
        terminal: String = s(TERMINAL),
        /// The quick panel's mixer button: a program, or empty for Settings › sound.
        #[serde(deserialize_with = "volume_mixer")]
        volume_mixer: String = String::new(),
    }
}

/// The terminal when the config names none.
pub const TERMINAL: &str = "hecate-seance";

/// The terminal the QML shell wrote into every config, from before hecate had its own.
const OLD_TERMINAL: &str = "kitty -1";

/// A file that still holds [`OLD_TERMINAL`] gets the default; anything else is the user's
/// (plain `kitty` keeps kitty).
fn terminal<'de, D: serde::Deserializer<'de>>(d: D) -> Result<String, D::Error> {
    let v = String::deserialize(d)?;
    Ok(if v == OLD_TERMINAL {
        Apps::default().terminal
    } else {
        v
    })
}

/// The mixer the QML shell wrote into every config: a script nothing installs.
const DEAD_MIXER: &str =
    "~/.config/hypr/hyprland/scripts/launch_first_available.sh \"pavucontrol-qt\" \"pavucontrol\"";

/// A file that still holds [`DEAD_MIXER`] gets the default; anything else is the user's.
fn volume_mixer<'de, D: serde::Deserializer<'de>>(d: D) -> Result<String, D::Error> {
    let v = String::deserialize(d)?;
    Ok(if v == DEAD_MIXER {
        Apps::default().volume_mixer
    } else {
        v
    })
}

section! {
    pub struct Audio {
        protection: AudioProtection = AudioProtection::default(),
    }
}

section! {
    /// Values in %.
    pub struct AudioProtection {
        enable: bool = false,
        max_allowed_increase: f64 = 10.0,
        max_allowed: f64 = 99.0,
    }
}

section! {
    pub struct Battery {
        low: i64 = 20,
        critical: i64 = 5,
        full: i64 = 101,
        automatic_suspend: bool = true,
        suspend: i64 = 3,
    }
}

section! {
    pub struct Light {
        night: NightLight = NightLight::default(),
    }
}

section! {
    pub struct NightLight {
        automatic: bool = true,
        /// "HH:mm", 24-hour.
        from: String = s("19:00"),
        to: String = s("06:30"),
        color_temperature: i64 = 5000,
    }
}

section! {
    pub struct Motion {
        reduced: bool = false,
    }
}

section! {
    pub struct Profile {
        display_name: String = String::new(),
    }
}

section! {
    pub struct Resources {
        update_interval: i64 = 3000,
        history_length: i64 = 60,
    }
}

section! {
    pub struct Sounds {
        pomodoro: bool = false,
        theme: String = s("freedesktop"),
    }
}

section! {
    /// Formats are Qt's (`QTime::toString`): "hh:mm" is 24h, "h:mm ap" 12h.
    pub struct Time {
        format: String = s("hh:mm"),
        short_date_format: String = s("dd/MM"),
        date_with_year_format: String = s("dd/MM/yyyy"),
        date_format: String = s("ddd, dd/MM"),
        pomodoro: Pomodoro = Pomodoro::default(),
        /// Seconds in the bar.
        second_precision: bool = false,
    }
}

section! {
    /// Seconds.
    pub struct Pomodoro {
        break_time: i64 = 300,
        cycles_before_long_break: i64 = 4,
        focus: i64 = 1500,
        long_break: i64 = 900,
    }
}

section! {
    pub struct Updates {
        enable_check: bool = true,
        /// Minutes.
        check_interval: i64 = 120,
        advise_update_threshold: i64 = 75,
        strongly_advise_update_threshold: i64 = 200,
    }
}

section! {
    pub struct Hyprland {
        idle: Idle = Idle::default(),
    }
}

section! {
    /// Seconds.
    pub struct Idle {
        lock: i64 = 300,
        screen_off: i64 = 600,
        suspend: i64 = 10800,
        /// While locked: the screens turn off after this long without input (0 = never).
        locked_screen_off: i64 = 30,
    }
}

section! {
    /// One bar, always at the top, with fixed segments.
    pub struct Bar {
        workspaces: BarWorkspaces = BarWorkspaces::default(),
        resources: BarResources = BarResources::default(),
        /// The weather service's settings.
        weather: Weather = Weather::default(),
        /// The Claude usage service's settings.
        ai_usage: AiUsage = AiUsage::default(),
    }
}

section! {
    pub struct BarWorkspaces {
        shown: i64 = 10,
        /// Holding Super names each workspace's top app after this long (ms).
        show_number_delay: i64 = 300,
    }
}

section! {
    pub struct BarResources {
        memory_warning_threshold: i64 = 95,
        swap_warning_threshold: i64 = 85,
        cpu_warning_threshold: i64 = 90,
    }
}

section! {
    pub struct Weather {
        enable: bool = false,
        city: String = String::new(),
        /// US customary units instead of metric.
        #[serde(rename = "useUSCS")]
        use_uscs: bool = false,
        /// Minutes.
        fetch_interval: i64 = 10,
    }
}

section! {
    pub struct AiUsage {
        token_limit: i64 = 1_000_000,
        update_interval: i64 = 60,
    }
}

section! {
    pub struct Tray {
        monochrome_icons: bool = true,
        show_item_id: bool = false,
        /// Makes `pinnedItems` a whitelist for the tray and a blacklist for the pinned area.
        invert_pinned_items: bool = true,
        pinned_items: Vec<Value> = vec![Value::String(s("Fcitx"))],
        filter_passive: bool = true,
    }
}

section! {
    pub struct Background {
        /// "blobs" (drawn by the compositor) or "wallpaper".
        mode: String = s("blobs"),
        /// Wallpaper only: press the picture into two tones of the palette.
        dither: bool = true,
        /// Wallpaper only: a picture per monitor (`monitorWallpapers`).
        per_monitor: bool = false,
        wallpaper_path: String = String::new(),
        /// `[{ monitor: "DP-1", path: "/..." }]`; the rest show `wallpaperPath`.
        monitor_wallpapers: Vec<Value> = Vec::new(),
        /// Wallpaper only: "folder" or "icloudAlbum" (`album` names it).
        source: String = s("folder"),
        album: String = String::new(),
        clock: DesktopClock = DesktopClock::default(),
        widgets: DesktopWidgets = DesktopWidgets::default(),
    }
}

section! {
    pub struct WallpaperSelector {
        /// Close the picker once a picture is set.
        close_after_selection: bool = true,
        /// "custom" (dragged into an order, `wallpaper_order.json`), "name", "name_rev",
        /// "time", "time_rev", "size" or "size_rev".
        sort_mode: String = s("time"),
    }
}

section! {
    pub struct DesktopClock {
        /// The rose sentence under the clock.
        narration: bool = true,
    }
}

section! {
    pub struct DesktopWidgets {
        /// "all" or "one" (just `monitor`).
        screens: String = s("all"),
        monitor: String = String::new(),
        /// "free" or "window".
        form: String = s("free"),
    }
}

section! {
    pub struct Lock {
        launch_on_startup: bool = false,
        /// Lock before every sleep. Only switched off together with `hyprland.idle.lock` = 0
        /// does the machine sleep unlocked.
        before_sleep: bool = true,
        show_media: bool = true,
        /// How much of a notification shows: "none", "count", "app" (who and how many) or "all".
        /// An app's rule can show less, never more.
        notifications: String = s("app"),
        security: LockSecurity = LockSecurity::default(),
    }
}

section! {
    pub struct LockSecurity {
        unlock_keyring: bool = true,
        require_password_to_power: bool = false,
    }
}

section! {
    pub struct Osd {
        /// Milliseconds.
        timeout: i64 = 1500,
    }
}

section! {
    pub struct Launcher {
        /// Your own names for apps: `{ "files": "yazi" }`. An exact alias wins.
        aliases: Map<String, Value> = Map::new(),
    }
}

section! {
    pub struct Search {
        non_app_result_delay: i64 = 30,
        engine_base_url: String = s("https://duckduckgo.com/?q="),
        excluded_sites: Vec<String> = vec![s("quora.com"), s("facebook.com")],
        clipboard_pins: Vec<Value> = Vec::new(),
        image_search: ImageSearch = ImageSearch::default(),
    }
}

section! {
    pub struct ImageSearch {
        image_search_engine_base_url: String = s("https://lens.google.com/uploadbyurl?url="),
        use_circle_selection: bool = false,
    }
}

section! {
    pub struct Language {
        translator: Translator = Translator::default(),
    }
}

section! {
    pub struct Translator {
        target_language: String = s("auto"),
    }
}

section! {
    pub struct Media {
        filter_duplicate_players: bool = true,
    }
}

section! {
    pub struct RegionSelector {
        target_regions: TargetRegions = TargetRegions::default(),
        rect: RegionRect = RegionRect::default(),
        circle: RegionCircle = RegionCircle::default(),
        annotation: RegionAnnotation = RegionAnnotation::default(),
    }
}

section! {
    pub struct TargetRegions {
        windows: bool = true,
        layers: bool = false,
        content: bool = true,
        show_label: bool = false,
        opacity: f64 = 0.3,
        content_region_opacity: f64 = 0.8,
        selection_padding: i64 = 5,
    }
}

section! {
    pub struct RegionRect {
        show_aim_lines: bool = true,
    }
}

section! {
    pub struct RegionCircle {
        stroke_width: i64 = 6,
        padding: i64 = 10,
    }
}

section! {
    pub struct RegionAnnotation {
        use_satty: bool = false,
    }
}

section! {
    /// Memento, the screen recorder (Settings › recording).
    pub struct ScreenRecord {
        /// Where recordings go; empty is `<XDG videos>/recordings`.
        save_path: String = String::new(),
        /// Where replay-buffer clips go; empty is `<XDG videos>/clips`.
        clips_path: String = String::new(),
        /// What you hear: the default output's monitor.
        system_audio: bool = false,
        /// The default input (its own track in MKV).
        microphone: bool = false,
        /// `mp4` or `mkv`.
        container: String = s("mp4"),
        /// `h264`, `h265` or `av1`.
        codec: String = s("h264"),
        /// `small`, `balanced`, `high` or `lossless`.
        quality: String = s("high"),
        /// Frames a second at most.
        frame_rate: i64 = 60,
        /// The pointer painted into the picture.
        pointer: bool = true,
        replay: ScreenRecordReplay = ScreenRecordReplay::default(),
    }
}

section! {
    /// The replay buffer: the last moments kept in memory, saved as a clip on the record key.
    pub struct ScreenRecordReplay {
        enable: bool = false,
        /// Seconds kept, 5 to 600.
        seconds: i64 = 30,
    }
}

section! {
    pub struct ScreenSnip {
        /// Only copy to the clipboard when empty.
        save_path: String = String::new(),
    }
}

section! {
    pub struct Calendars {
        /// Minutes.
        sync_interval: i64 = 15,
        /// "local", or an account's calendar such as "icloud: home".
        new_events_to: String = s("local"),
    }
}

section! {
    /// Claude is opt-in: nothing is installed or sent until this is on.
    pub struct Claude {
        enable: bool = false,
        bridge: ClaudeBridge = ClaudeBridge::default(),
    }
}

section! {
    pub struct ClaudeBridge {
        enable: bool = true,
        notifications: bool = true,
    }
}

section! {
    pub struct Apple {
        apple_id: String = String::new(),
        airpods: AirPods = AirPods::default(),
        photos: Photos = Photos::default(),
        drive: Drive = Drive::default(),
        cider: Cider = Cider::default(),
    }
}

section! {
    pub struct AirPods {
        enable: bool = false,
        pause_on_remove: bool = true,
    }
}

section! {
    pub struct Photos {
        /// Minutes.
        rotate: i64 = 60,
        sync_hours: i64 = 6,
    }
}

section! {
    pub struct Drive {
        enable: bool = false,
        remote: String = s("icloud"),
        path: String = s("~/iCloud"),
    }
}

section! {
    pub struct Cider {
        enable: bool = false,
        url: String = s("http://localhost:10767"),
        /// Empty reads it from the keyring.
        token: String = String::new(),
    }
}

section! {
    pub struct Hacks {
        /// Milliseconds.
        arbitrary_race_condition_delay: i64 = 20,
    }
}

section! {
    /// The repos desktop widget.
    pub struct Repos {
        path: String = s("~/src"),
        fetch: bool = true,
    }
}

section! {
    /// hecate-greetd.
    pub struct Greeter {
        share: bool = true,
        displays: bool = true,
        input: bool = true,
        /// Seconds without input before the login screen turns the monitors off; 0 never.
        screen_off: i64 = 300,
        /// Off, a login starts at a typed name and nobody is shown.
        list_users: bool = true,
    }
}

fn strings(v: &[&str]) -> Vec<String> {
    v.iter().map(|x| s(x)).collect()
}

section! {
    /// Gamepad mode and the shell's pad actions (plan part 11). All optional.
    pub struct Gamepad {
        enable: bool = true,
        /// `view+menu` (`minus+plus` on a Nintendo pad: the same two buttons), or one button by
        /// name: `guide` (`home`) for machines without Steam, `capture`, a grip (`L4`, `R4`, `L5`,
        /// `R5`).
        button: String = s("view+menu"),
        /// Shell button and chords to actions, over games too.
        binds: BTreeMap<String, String> = [
            ("View+Menu", "menu"),
            ("View+Menu+RB", "screenshot"),
            ("View+Menu+LB", "record"),
            ("View+Menu+Up", "volume +5"),
            ("View+Menu+Down", "volume -5"),
            ("View+Menu+Y", "mic-mute"),
            ("View+Menu+X", "keyboard"),
        ]
        .into_iter()
        .map(|(k, v)| (s(k), s(v)))
        .collect(),
        /// The shell menu over a game.
        menu: Vec<String> = strings(&[
            "screenshot", "record", "volume", "mic-mute", "gamemode", "wisp", "notifications", "quit-game", "session",
        ]),
        /// The square menu's eight cells, clockwise from up (up, up-right, right, ...).
        square: Vec<String> = strings(&[
            "launcher", "quick", "notifications", "session", "home", "screenshot", "windows", "media",
        ]),
        /// Programs (or window app ids) that are always a game while focused.
        games: Vec<String> = Vec::new(),
        /// Programs that never count as a game by holding a pad: browsers (one that ran a
        /// Gamepad API page keeps the pad open until restarted) and input remappers.
        ignore: Vec<String> = crate::services::gamepad::owner::default_ignore(),
        art: GamepadArt = GamepadArt::default(),
        /// Stick dead zone, 0..1.
        deadzone: f64 = 0.35,
        rumble: bool = true,
        /// Per-controller button maps, keyed by `vendor:product` in hex (`057e:2009`) or by a
        /// part of the pad's name. Laid over the built-in maps (Nintendo pads: Capture on
        /// `BTN_Z`, Nintendo glyphs). `pad-map.py` (cakeos plan, G12) writes one.
        controllers: BTreeMap<String, GamepadController> = BTreeMap::new(),
    }
}

section! {
    /// One controller's map (`gamepad.controllers`).
    pub struct GamepadController {
        /// Glyphs and labels: `nintendo` (B at the bottom), `plusminus` (- and + with A at the
        /// bottom), `xbox` (One/Series), `360`; empty: from the ids.
        layout: String = String::new(),
        /// Face buttons by their label rather than their place: on a Nintendo pad, A (right)
        /// confirms and B (bottom) goes back, like the Switch's own menus. Games are not
        /// affected; they read the pad themselves.
        labels: bool = false,
        /// evdev key code (`BTN_START`, `BTN_TRIGGER_HAPPY1`, `0x2c0`) to the shell's button name
        /// (`Menu`, `View`, `Guide`, `Capture`, `L4`, `R4`, `L5`, `R5`, `A`, ...), or `none` to
        /// ignore the code.
        buttons: BTreeMap<String, String> = BTreeMap::new(),
    }
}

section! {
    pub struct GamepadArt {
        /// Covers other than the focused one dithered to the haiiro palette.
        dither: bool = true,
    }
}
