//! What holds idle off, and which of the idle times each one holds (plan part 3, "What holds
//! idle off"). Pure: the service feeds it and turns the answer into ext-idle-notify objects.
//!
//! A held time has no notification at all; when the hold ends a new one is made, so the time
//! counts again from that moment rather than firing at once for an idle that started while it
//! was held (a long Game Mode evening doesn't lock the second it ends).
//!
//! Wayland idle inhibitors (mpv, games, keep-awake, Crossroads' `Inhibit`) and hecate's
//! fullscreen rule are not listed here: hecate applies them to the notifications itself.

/// One reason idle is held off, as the quick panel or Settings could show it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Hold {
    /// `org.freedesktop.ScreenSaver.Inhibit` (Steam, SDL games, browsers): who asked, and why.
    ScreenSaver { app: String, reason: String },
    /// A logind inhibitor on `idle` (`systemd-inhibit --what=idle`).
    Logind,
    /// A game holds a pad (the owner check), covering cutscenes with no input.
    PadGame,
    /// Game Mode is on.
    GameMode,
    /// The screen or a window is being captured (a cast, a recording, a share).
    Capture,
    /// An alarm rings, or will again when its snooze is over.
    Alarm,
}

/// Holds the shell's panels report (the service finds the D-Bus ones itself).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Source {
    PadGame,
    GameMode,
    Capture,
    Alarm,
}

impl Source {
    pub const ALL: [Source; 4] = [Source::PadGame, Source::GameMode, Source::Capture, Source::Alarm];

    pub fn hold(self) -> Hold {
        match self {
            Source::PadGame => Hold::PadGame,
            Source::GameMode => Hold::GameMode,
            Source::Capture => Hold::Capture,
            Source::Alarm => Hold::Alarm,
        }
    }

    pub(super) fn bit(self) -> u8 {
        match self {
            Source::PadGame => 1,
            Source::GameMode => 2,
            Source::Capture => 4,
            Source::Alarm => 8,
        }
    }
}

/// Which times are held.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Slots {
    pub lock: bool,
    pub screen_off: bool,
    pub suspend: bool,
    /// The screens turning off while locked.
    pub locked_screen_off: bool,
}

impl Hold {
    /// What this hold holds.
    pub fn slots(&self) -> Slots {
        match self {
            // "all three": a game, a video or a download keeps the machine awake.
            Hold::ScreenSaver { .. } | Hold::Logind | Hold::PadGame => Slots {
                lock: true,
                screen_off: true,
                suspend: true,
                locked_screen_off: false,
            },
            // Decided 2026-12-12: no lock, no black screen, but the sleep timer still runs.
            Hold::GameMode => Slots {
                lock: true,
                screen_off: true,
                suspend: false,
                locked_screen_off: false,
            },
            // Decided 2026-12-12: a shared or recorded screen must neither go black nor lock,
            // which holds for a locked screen too (its viewers see the lock, not black).
            Hold::Capture => Slots {
                lock: true,
                screen_off: true,
                suspend: false,
                locked_screen_off: true,
            },
            // only the sleep: a snoozed alarm has to come back, a dark or locked screen is fine
            Hold::Alarm => Slots {
                suspend: true,
                ..Slots::default()
            },
        }
    }
}

/// Everything `holds` holds together.
pub fn held(holds: &[Hold]) -> Slots {
    holds.iter().fold(Slots::default(), |a, h| {
        let s = h.slots();
        Slots {
            lock: a.lock || s.lock,
            screen_off: a.screen_off || s.screen_off,
            suspend: a.suspend || s.suspend,
            locked_screen_off: a.locked_screen_off || s.locked_screen_off,
        }
    })
}

/// The notification slots, in [`plan`]'s order.
pub const LOCK: usize = 0;
pub const SCREEN_OFF: usize = 1;
pub const SUSPEND: usize = 2;
pub const LOCKED_SCREEN_OFF: usize = 3;
/// A one-second input-idle notification that tells how long the seat has been idle (for
/// `GetSessionIdleTime` and Mutter's `GetIdletime`).
pub const PROBE: usize = 4;
/// Shortly before [`LOCK`] or [`SCREEN_OFF`], whichever comes first.
pub const DIM: usize = 5;
pub const SLOTS: usize = 6;

/// How long the probe waits: the idle time is the time since it fired, plus this.
pub const PROBE_MS: u32 = 1000;

/// One notification the service should hold.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Want {
    pub ms: u32,
    /// An input-idle notification (ext-idle-notify v2): Wayland inhibitors don't hold it.
    pub input: bool,
}

/// The idle times in seconds, as [`super::Times`] has them.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Seconds {
    pub lock: u32,
    pub screen_off: u32,
    pub suspend: u32,
    pub locked_screen_off: u32,
    /// How long before the lock or the screens turning off they dim.
    pub dim: u32,
}

/// When the screens dim: `dim` seconds before the first of the lock and the screens turning
/// off that isn't held. `None` when neither will come, or it comes too soon to warn of.
fn dim_after(s: Seconds, locked: bool, held: Slots) -> Option<u32> {
    if locked || s.dim == 0 {
        return None;
    }
    let first = [(s.lock, held.lock), (s.screen_off, held.screen_off)]
        .into_iter()
        .filter_map(|(secs, held)| (secs > 0 && !held).then_some(secs))
        .min()?;
    first.checked_sub(s.dim).filter(|after| *after > 0)
}

/// The notifications to hold now. `input_idle` is whether hecate offers ext-idle-notify v2.
///
/// While locked, the screens turn off after `locked_screen_off` without input, whatever video
/// or game inhibits idle behind the lock (an input-idle notification ignores inhibitors); only
/// a capture holds it. Without v2 it falls back to an ordinary notification.
pub fn plan(s: Seconds, locked: bool, held: Slots, input_idle: bool) -> [Option<Want>; SLOTS] {
    let normal = |secs: u32, hold: bool| {
        (secs > 0 && !hold).then_some(Want {
            ms: secs * 1000,
            input: false,
        })
    };
    [
        normal(s.lock, held.lock),
        normal(s.screen_off, held.screen_off),
        normal(s.suspend, held.suspend),
        (locked && s.locked_screen_off > 0 && !held.locked_screen_off).then_some(Want {
            ms: s.locked_screen_off * 1000,
            input: input_idle,
        }),
        Some(Want {
            ms: PROBE_MS,
            input: input_idle,
        }),
        normal(dim_after(s, locked, held).unwrap_or(0), false),
    ]
}

/// A logind `BlockInhibited` value ("sleep:idle:handle-lid-switch") names `idle`.
pub fn logind_holds_idle(block_inhibited: &str) -> bool {
    block_inhibited.split(':').any(|w| w == "idle")
}

/// What the session menu and the hand-back call an app: the last part of its id or name,
/// first letter up ("app.zen_browser.zen" -> "Zen"); "An app" when there is none.
pub fn app_name(id: &str) -> String {
    let last = id
        .trim()
        .trim_end_matches(".desktop")
        .rsplit('.')
        .next()
        .unwrap_or("")
        .replace(['_', '-'], " ");
    let mut chars = last.trim().chars();
    match chars.next() {
        Some(c) => c.to_uppercase().chain(chars).collect(),
        None => "An app".into(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const S: Seconds = Seconds {
        lock: 300,
        screen_off: 600,
        suspend: 10800,
        locked_screen_off: 30,
        dim: 10,
    };

    fn ms(w: Option<Want>) -> Option<u32> {
        w.map(|w| w.ms)
    }

    /// Each row of plan part 3's "What holds idle off" that the service applies itself.
    #[test]
    fn each_hold_holds_what_the_plan_says() {
        let all = Slots {
            lock: true,
            screen_off: true,
            suspend: true,
            locked_screen_off: false,
        };
        let ss = Hold::ScreenSaver {
            app: "Steam".into(),
            reason: "game".into(),
        };
        assert_eq!(ss.slots(), all, "ScreenSaver.Inhibit: all three");
        assert_eq!(Hold::Logind.slots(), all, "logind idle inhibitor: all three");
        assert_eq!(Hold::PadGame.slots(), all, "a game holds the pad: all three");
        let game_mode = Hold::GameMode.slots();
        assert!(
            game_mode.lock && game_mode.screen_off,
            "Game Mode: lock and screen off"
        );
        assert!(!game_mode.suspend, "Game Mode: suspend still follows its timer");
        assert!(
            !game_mode.locked_screen_off,
            "Game Mode changes nothing while locked"
        );
        let capture = Hold::Capture.slots();
        assert!(capture.lock && capture.screen_off && !capture.suspend);
        assert!(
            capture.locked_screen_off,
            "a shared locked screen doesn't go black"
        );
        assert_eq!(
            Hold::Alarm.slots(),
            Slots {
                suspend: true,
                ..Slots::default()
            },
            "an alarm due again: awake, but it may lock and go black"
        );
        assert_eq!(held(&[]), Slots::default());
        assert_eq!(
            held(&[Hold::GameMode, Hold::Capture]),
            Slots {
                lock: true,
                screen_off: true,
                suspend: false,
                locked_screen_off: true
            }
        );
    }

    #[test]
    fn the_plan_drops_held_times_and_adds_the_locked_one() {
        let free = plan(S, false, Slots::default(), true);
        assert_eq!(ms(free[LOCK]), Some(300_000));
        assert_eq!(ms(free[SCREEN_OFF]), Some(600_000));
        assert_eq!(ms(free[SUSPEND]), Some(10_800_000));
        assert_eq!(free[LOCKED_SCREEN_OFF], None, "only while locked");
        assert_eq!(
            free[PROBE],
            Some(Want {
                ms: PROBE_MS,
                input: true
            })
        );
        assert!(
            free[..3].iter().flatten().all(|w| !w.input),
            "inhibitors hold the three"
        );

        let game = plan(S, false, held(&[Hold::GameMode]), true);
        assert_eq!(game[LOCK], None);
        assert_eq!(game[SCREEN_OFF], None);
        assert_eq!(ms(game[SUSPEND]), Some(10_800_000));

        let locked = plan(S, true, Slots::default(), true);
        assert_eq!(
            locked[LOCKED_SCREEN_OFF],
            Some(Want {
                ms: 30_000,
                input: true
            }),
            "an input-idle notification: a video behind the lock doesn't keep it on"
        );
        let locked_game = plan(S, true, held(&[Hold::GameMode, Hold::PadGame]), true);
        assert!(
            locked_game[LOCKED_SCREEN_OFF].is_some(),
            "Game Mode doesn't change the lock"
        );
        let locked_cast = plan(S, true, held(&[Hold::Capture]), true);
        assert_eq!(locked_cast[LOCKED_SCREEN_OFF], None);

        let old = plan(S, true, Slots::default(), false);
        assert!(!old[LOCKED_SCREEN_OFF].unwrap().input, "v1 hecate: falls back");
        assert!(!old[PROBE].unwrap().input);

        let never = Seconds {
            locked_screen_off: 0,
            ..Seconds::default()
        };
        let p = plan(never, true, Slots::default(), true);
        assert!(p[..4].iter().all(Option::is_none), "0 = never");
    }

    #[test]
    fn dims_before_whichever_comes_first() {
        let dim = |s: Seconds, locked: bool, holds: &[Hold]| ms(plan(s, locked, held(holds), true)[DIM]);
        assert_eq!(dim(S, false, &[]), Some(290_000), "before the lock");
        let no_lock = Seconds { lock: 0, ..S };
        assert_eq!(
            dim(no_lock, false, &[]),
            Some(590_000),
            "before the screens go off"
        );
        let sooner = Seconds { screen_off: 60, ..S };
        assert_eq!(dim(sooner, false, &[]), Some(50_000));
        assert_eq!(dim(S, true, &[]), None, "not over the lock screen");
        assert_eq!(dim(S, false, &[Hold::Capture]), None, "both are held");
        let neither = Seconds {
            screen_off: 0,
            ..no_lock
        };
        assert_eq!(dim(neither, false, &[]), None, "never locks, never turns off");
        assert_eq!(dim(Seconds { dim: 0, ..S }, false, &[]), None, "0 = never");
        let short = Seconds { lock: 10, ..S };
        assert_eq!(dim(short, false, &[]), None, "no room for a warning");
        assert!(
            !plan(S, false, Slots::default(), true)[DIM].unwrap().input,
            "a video holds it like the lock"
        );
    }

    #[test]
    fn logind_and_names() {
        assert!(logind_holds_idle("idle"));
        assert!(logind_holds_idle("sleep:idle:handle-lid-switch"));
        assert!(!logind_holds_idle("sleep:handle-power-key"));
        assert!(!logind_holds_idle(""));
        assert!(!logind_holds_idle("idler"));
        assert_eq!(app_name("app.zen_browser.zen"), "Zen");
        assert_eq!(app_name("org.mozilla.firefox.desktop"), "Firefox");
        assert_eq!(app_name("Steam"), "Steam");
        assert_eq!(app_name(""), "An app");
    }
}
