//! The owner check against G0's phases on David's PC, rebuilt as fake `/proc` and `/sys`
//! trees; the mode table; the pad bookkeeping.

use std::collections::BTreeMap;
use std::fs;
use std::os::unix::fs::symlink;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use super::mode::{Activity, Mode, Switch};
use super::nodes::{self, Roots};
use super::owner::{Focus, Owner, Rules, default_ignore};
use super::pads::{self, Battery, Button, Connection, Kind, PadId, RawPad};
use super::{Paths, activity, check, testpad};

/// A fake machine.
struct Machine {
    dir: tempfile::TempDir,
}

/// `BTN_GAMEPAD` set, as a pad's `KEY` capability (David's pad: `7cdb000000000000 0 0 0 0`).
const PAD_KEY: &str = "7cdb000000000000 0 0 0 0";
const PAD_ABS: &str = "3003f";
/// The dongle's "System Control" node: keys but no BTN_GAMEPAD, some ABS (G0 "wrong" 3).
const DONGLE_KEY: &str = "c000 10000000000000 0";
const DONGLE_ABS: &str = "100000000";

impl Machine {
    fn new() -> Machine {
        let m = Machine {
            dir: tempfile::tempdir().unwrap(),
        };
        fs::create_dir_all(m.sys().join("class/input")).unwrap();
        fs::create_dir_all(m.proc()).unwrap();
        m
    }

    fn sys(&self) -> PathBuf {
        self.dir.path().join("sys")
    }
    fn dev(&self) -> PathBuf {
        self.dir.path().join("dev")
    }
    fn proc(&self) -> PathBuf {
        self.dir.path().join("proc")
    }

    fn paths(&self) -> Paths {
        Paths {
            roots: Roots {
                sys: self.sys(),
                dev: self.dev(),
                any_virtual: false,
            },
            proc: self.proc(),
            uid: unsafe { libc::getuid() },
        }
    }

    /// An input device with one event node (and js/hidraw when given). Returns `/dev/input/eventN`.
    #[allow(clippy::too_many_arguments)]
    fn input(
        &self,
        devpath: &str,
        event: u32,
        js: Option<u32>,
        hidraw: Option<u32>,
        name: &str,
        ids: (u16, u16, u16),
        key: &str,
        abs: &str,
    ) -> PathBuf {
        let hid = self.sys().join(devpath);
        let input = hid.join(format!("input/input{event}"));
        fs::create_dir_all(input.join("capabilities")).unwrap();
        fs::create_dir_all(input.join("id")).unwrap();
        fs::write(input.join("capabilities/key"), key).unwrap();
        fs::write(input.join("capabilities/abs"), abs).unwrap();
        fs::write(input.join("id/bustype"), format!("{:04x}", ids.0)).unwrap();
        fs::write(input.join("id/vendor"), format!("{:04x}", ids.1)).unwrap();
        fs::write(input.join("id/product"), format!("{:04x}", ids.2)).unwrap();
        fs::write(input.join("name"), format!("{name}\n")).unwrap();
        let ev = input.join(format!("event{event}"));
        fs::create_dir_all(&ev).unwrap();
        symlink(&input, ev.join("device")).unwrap();
        if let Some(j) = js {
            fs::create_dir_all(input.join(format!("js{j}"))).unwrap();
        }
        if let Some(h) = hidraw {
            fs::create_dir_all(hid.join(format!("hidraw/hidraw{h}"))).unwrap();
        }
        symlink(&ev, self.sys().join(format!("class/input/event{event}"))).unwrap();
        self.dev().join(format!("input/event{event}"))
    }

    /// David's real pad (GameSir dongle on xpad, `event30`/`js0`, `hidraw9`).
    fn real_pad(&self) -> PathBuf {
        self.input(
            "devices/pci0000:00/usb1/1-2/1-2:1.0",
            30,
            Some(0),
            Some(9),
            "Generic X-Box pad",
            (0x03, 0x3537, 0x103e),
            PAD_KEY,
            PAD_ABS,
        )
    }

    /// Steam's virtual pad (`event259`/`js2`).
    fn steam_pad(&self) -> PathBuf {
        self.input(
            "devices/virtual/input",
            259,
            Some(2),
            None,
            "Microsoft X-Box 360 pad 0",
            (0x06, 0x28de, 0x11ff),
            PAD_KEY,
            PAD_ABS,
        )
    }

    /// The dongle's keyboard-style node udev tags as a joystick (`event25`).
    fn dongle(&self) -> PathBuf {
        self.input(
            "devices/pci0000:00/usb1/1-3/1-3:1.1",
            25,
            None,
            None,
            "2.4G Wireless System Control",
            (0x03, 0x1234, 0x5678),
            DONGLE_KEY,
            DONGLE_ABS,
        )
    }

    /// OpenTabletDriver's virtual tablet with a js node (`js1`): virtual, not Steam's.
    fn tablet(&self) -> PathBuf {
        self.input(
            "devices/virtual/input",
            40,
            Some(1),
            None,
            "OpenTabletDriver Virtual Tablet",
            (0x06, 0x0000, 0x0000),
            PAD_KEY,
            PAD_ABS,
        )
    }

    fn proc_(&self, p: P) -> i32 {
        let dir = self.proc().join(p.pid.to_string());
        fs::create_dir_all(dir.join("fd")).unwrap();
        let comm: String = p.name.chars().take(15).collect();
        fs::write(
            dir.join("stat"),
            format!("{} ({}) S {} 1 1 0 -1", p.pid, comm, p.ppid),
        )
        .unwrap();
        let mut cmd: Vec<u8> = Vec::new();
        cmd.extend(format!("/usr/bin/{}", p.name).bytes());
        for a in p.args {
            cmd.push(0);
            cmd.extend(a.bytes());
        }
        cmd.push(0);
        fs::write(dir.join("cmdline"), cmd).unwrap();
        let env: Vec<u8> = p.env.iter().flat_map(|e| e.bytes().chain([0])).collect();
        fs::write(dir.join("environ"), env).unwrap();
        fs::write(dir.join("cgroup"), p.cgroup).unwrap();
        symlink(format!("/usr/bin/{}", p.name), dir.join("exe")).unwrap();
        for (i, n) in p.holds.iter().enumerate() {
            symlink(n, dir.join("fd").join((10 + i).to_string())).unwrap();
        }
        // stdin, something irrelevant
        symlink("/dev/null", dir.join("fd/0")).unwrap();
        p.pid
    }
}

#[derive(Default)]
struct P<'a> {
    pid: i32,
    ppid: i32,
    name: &'a str,
    args: &'a [&'a str],
    env: &'a [&'a str],
    holds: Vec<PathBuf>,
    cgroup: &'a str,
}

fn focus(id: u64, pid: Option<i32>, app_id: &str, fullscreen: bool) -> Focus {
    Focus {
        id,
        pid,
        app_id: Some(app_id.to_owned()),
        title: None,
        fullscreen,
        others: Default::default(),
        shared: false,
    }
}

/// The same with the pids of the other open windows.
fn focus_among(id: u64, pid: i32, app_id: &str, others: &[i32]) -> Focus {
    Focus {
        others: others.iter().copied().filter(|p| *p != pid).collect(),
        shared: others.contains(&pid),
        ..focus(id, Some(pid), app_id, false)
    }
}

fn rules() -> Rules {
    Rules {
        games: Vec::new(),
        ignore: default_ignore(),
        self_pid: 1,
    }
}

/// Steam's client (holds the real pad and uinput, always) plus its webhelper.
fn steam(m: &Machine, pad: &Path, args: &[&str]) -> i32 {
    m.proc_(P {
        pid: 1000,
        ppid: 1,
        name: "steam",
        args,
        holds: vec![pad.to_owned(), m.dev().join("uinput")],
        ..Default::default()
    });
    m.proc_(P {
        pid: 1001,
        ppid: 1000,
        name: "steamwebhelper",
        ..Default::default()
    })
}

fn decide(m: &Machine, f: Option<&Focus>) -> Owner {
    check(&m.paths(), f, &rules())
}

#[test]
fn pad_nodes_are_chosen_by_capabilities() {
    let m = Machine::new();
    let real = m.real_pad();
    let steam = m.steam_pad();
    m.dongle();
    m.tablet();
    let found = nodes::scan(&m.paths().roots);
    let events: Vec<&Path> = found.iter().map(|n| n.event.as_path()).collect();
    assert_eq!(events, [real.as_path(), steam.as_path()]);
    let all: Vec<PathBuf> = found[0].all().map(Path::to_owned).collect();
    assert_eq!(
        all,
        [real.clone(), m.dev().join("input/js0"), m.dev().join("hidraw9")]
    );
    assert!(found[1].is_steam_virtual());
    assert!(!found[0].virtual_);
    // HECATE_TEST_PADS counts any uinput pad.
    let mut roots = m.paths().roots;
    roots.any_virtual = true;
    assert_eq!(nodes::scan(&roots).len(), 3);
}

#[test]
fn bits_parse_most_significant_word_first() {
    let b = nodes::parse_bits(PAD_KEY);
    assert!(b.contains(&nodes::BTN_GAMEPAD));
    assert!(!nodes::parse_bits(DONGLE_KEY).contains(&nodes::BTN_GAMEPAD));
    assert_eq!(nodes::parse_bits("3"), [0, 1].into());
    assert_eq!(nodes::parse_bits("1 0"), [64].into());
}

// ── G0's phases ──

#[test]
fn idle_and_steam_idle_are_free() {
    let m = Machine::new();
    let pad = m.real_pad();
    let foot = m.proc_(P {
        pid: 500,
        ppid: 1,
        name: "foot",
        ..Default::default()
    });
    assert_eq!(
        decide(&m, Some(&focus(1, Some(foot), "foot", false))),
        Owner::Free
    );
    let web = steam(&m, &pad, &[]);
    assert_eq!(
        decide(&m, Some(&focus(2, Some(web), "steam", false))),
        Owner::Free
    );
    assert_eq!(decide(&m, None), Owner::Free);
}

#[test]
fn native_steam_game_holding_the_real_pad() {
    let m = Machine::new();
    let pad = m.real_pad();
    steam(&m, &pad, &[]);
    let celeste = m.proc_(P {
        pid: 2000,
        ppid: 1000,
        name: "Celeste.bin.x86_64",
        env: &["SteamAppId=504230"],
        holds: vec![pad.clone()],
        ..Default::default()
    });
    assert_eq!(
        decide(&m, Some(&focus(3, Some(celeste), "Celeste", true))),
        Owner::Game {
            pid: celeste,
            app_id: Some("504230".into()),
            window: Some(3)
        }
    );
}

#[test]
fn proton_game_in_gamescope_through_winedevice() {
    let m = Machine::new();
    let pad = m.real_pad();
    let vpad = m.steam_pad();
    steam(&m, &pad, &[]);
    let gamescope = m.proc_(P {
        pid: 3000,
        ppid: 1000,
        name: "gamescope",
        ..Default::default()
    });
    m.proc_(P {
        pid: 3001,
        ppid: gamescope,
        name: "reaper",
        env: &["SteamAppId=3357650"],
        ..Default::default()
    });
    m.proc_(P {
        pid: 3002,
        ppid: 3001,
        name: "PRAGMATA.exe",
        env: &["STEAM_COMPAT_APP_ID=3357650"],
        ..Default::default()
    });
    let winedevice = m.proc_(P {
        pid: 3003,
        ppid: 3001,
        name: "winedevice.exe",
        env: &["STEAM_COMPAT_APP_ID=3357650"],
        holds: vec![vpad, m.dongle()],
        ..Default::default()
    });
    assert_eq!(
        decide(&m, Some(&focus(4, Some(gamescope), "gamescope", true))),
        Owner::Game {
            pid: winedevice,
            app_id: Some("3357650".into()),
            window: Some(4)
        }
    );
}

#[test]
fn holder_outside_the_tree_matches_by_app_id() {
    let m = Machine::new();
    let pad = m.real_pad();
    let vpad = m.steam_pad();
    steam(&m, &pad, &[]);
    let gamescope = m.proc_(P {
        pid: 3000,
        ppid: 1,
        name: "gamescope",
        ..Default::default()
    });
    m.proc_(P {
        pid: 3002,
        ppid: gamescope,
        name: "PRAGMATA.exe",
        env: &["STEAM_COMPAT_APP_ID=3357650"],
        ..Default::default()
    });
    // wineserver started winedevice: it is not below gamescope.
    let winedevice = m.proc_(P {
        pid: 4000,
        ppid: 1,
        name: "winedevice.exe",
        env: &["STEAM_COMPAT_APP_ID=3357650"],
        holds: vec![vpad],
        ..Default::default()
    });
    let o = decide(&m, Some(&focus(4, Some(gamescope), "gamescope", true)));
    assert_eq!(
        o,
        Owner::Game {
            pid: winedevice,
            app_id: Some("3357650".into()),
            window: Some(4)
        }
    );
}

/// `foot --server` (or `kitty -1`): one process owns every terminal window, and a game started
/// from one of them is below all of them.
#[test]
fn a_game_started_from_a_terminal_is_not_the_terminals() {
    let m = Machine::new();
    let pad = m.real_pad();
    let foot = m.proc_(P {
        pid: 500,
        ppid: 1,
        name: "foot",
        args: &["--server"],
        ..Default::default()
    });
    let shell = m.proc_(P {
        pid: 501,
        ppid: foot,
        name: "nu",
        ..Default::default()
    });
    let stk = m.proc_(P {
        pid: 502,
        ppid: shell,
        name: "supertuxkart",
        holds: vec![pad.clone()],
        ..Default::default()
    });
    let game = |window| Owner::Game {
        pid: stk,
        app_id: None,
        window: Some(window),
    };
    // three terminals and the game's own window: only that one is the game
    let open = [foot, foot, stk];
    assert_eq!(
        decide(&m, Some(&focus_among(1, foot, "foot", &open))),
        Owner::Free
    );
    assert_eq!(
        decide(
            &m,
            Some(&focus_among(3, stk, "supertuxkart", &[foot, foot, foot]))
        ),
        game(3)
    );
    // the last terminal left, with the game's window open beside it
    assert_eq!(
        decide(&m, Some(&focus_among(1, foot, "foot", &[stk]))),
        Owner::Free
    );
    // a game with no window of its own plays in its terminal, but not in one of several: which
    // of them can't be told
    assert_eq!(decide(&m, Some(&focus_among(1, foot, "foot", &[]))), game(1));
    assert_eq!(
        decide(&m, Some(&focus_among(1, foot, "foot", &[foot]))),
        Owner::Free
    );
}

/// Steam or a Proton game started from a terminal: neither the client's games nor Proton's
/// helpers make the terminal a game.
#[test]
fn steam_and_proton_below_a_terminal_are_not_the_terminals() {
    let m = Machine::new();
    let pad = m.real_pad();
    let kitty = m.proc_(P {
        pid: 500,
        ppid: 1,
        name: "kitty",
        ..Default::default()
    });
    let steam = m.proc_(P {
        pid: 1000,
        ppid: kitty,
        name: "steam",
        args: &["-gamepadui"],
        holds: vec![pad.clone()],
        ..Default::default()
    });
    m.proc_(P {
        pid: 2000,
        ppid: steam,
        name: "Celeste.bin.x86_64",
        env: &["SteamAppId=504230"],
        holds: vec![pad.clone()],
        ..Default::default()
    });
    assert_eq!(
        decide(&m, Some(&focus_among(1, kitty, "kitty", &[]))),
        Owner::Free
    );
    // gamescope runs Big Picture as its child: there it does count
    let gamescope = m.proc_(P {
        pid: 3000,
        ppid: 1,
        name: "gamescope",
        ..Default::default()
    });
    m.proc_(P {
        pid: 3001,
        ppid: gamescope,
        name: "steam",
        args: &["-gamepadui"],
        ..Default::default()
    });
    assert!(matches!(
        decide(&m, Some(&focus_among(2, gamescope, "gamescope", &[kitty]))),
        Owner::Game { pid: 3001, .. }
    ));

    // the game's window is its .exe; winedevice, its sibling, holds the pad for it
    let foot = m.proc_(P {
        pid: 600,
        ppid: 1,
        name: "foot",
        ..Default::default()
    });
    let exe = m.proc_(P {
        pid: 601,
        ppid: foot,
        name: "Game.exe",
        env: &["STEAM_COMPAT_APP_ID=77"],
        ..Default::default()
    });
    let wine = m.proc_(P {
        pid: 602,
        ppid: foot,
        name: "winedevice.exe",
        env: &["STEAM_COMPAT_APP_ID=77"],
        holds: vec![pad],
        ..Default::default()
    });
    assert_eq!(
        decide(&m, Some(&focus_among(3, foot, "foot", &[exe]))),
        Owner::Free
    );
    assert_eq!(
        decide(&m, Some(&focus_among(4, exe, "game.exe", &[foot]))),
        Owner::Game {
            pid: wine,
            app_id: Some("77".into()),
            window: Some(4)
        }
    );
}

#[test]
fn sdl_game_wins_over_the_browser_holding_too() {
    let m = Machine::new();
    let pad = m.real_pad();
    steam(&m, &pad, &[]);
    m.proc_(P {
        pid: 600,
        ppid: 1,
        name: "zen",
        holds: vec![pad.clone()],
        ..Default::default()
    });
    let stk = m.proc_(P {
        pid: 700,
        ppid: 1,
        name: "supertuxkart",
        holds: vec![pad.clone()],
        ..Default::default()
    });
    assert_eq!(
        decide(&m, Some(&focus(5, Some(stk), "supertuxkart", true))),
        Owner::Game {
            pid: stk,
            app_id: None,
            window: Some(5)
        }
    );
}

#[test]
fn browser_holding_the_pad_is_ignored_unless_listed() {
    let m = Machine::new();
    let pad = m.real_pad();
    steam(&m, &pad, &[]);
    let zen = m.proc_(P {
        pid: 600,
        ppid: 1,
        name: "zen",
        holds: vec![pad.clone(), m.dongle()],
        ..Default::default()
    });
    m.proc_(P {
        pid: 601,
        ppid: zen,
        name: "Isolated Web Co",
        ..Default::default()
    });
    let f = focus(6, Some(zen), "zen", false);
    assert_eq!(decide(&m, Some(&f)), Owner::Free);
    let mut r = rules();
    r.games = vec!["zen".into()];
    assert!(matches!(
        check(&m.paths(), Some(&f), &r),
        Owner::Game { pid: 600, .. }
    ));
}

#[test]
fn background_game_does_not_count() {
    let m = Machine::new();
    let pad = m.real_pad();
    let web = steam(&m, &pad, &[]);
    m.proc_(P {
        pid: 2000,
        ppid: 1000,
        name: "Celeste.bin.x86_64",
        env: &["SteamAppId=504230"],
        holds: vec![pad.clone()],
        ..Default::default()
    });
    let foot = m.proc_(P {
        pid: 500,
        ppid: 1,
        name: "foot",
        ..Default::default()
    });
    assert_eq!(
        decide(&m, Some(&focus(1, Some(foot), "foot", false))),
        Owner::Free
    );
    // Steam's own window doesn't take in the games Steam started.
    assert_eq!(
        decide(&m, Some(&focus(2, Some(web), "steam", false))),
        Owner::Free
    );
    assert_eq!(
        decide(&m, Some(&focus(2, Some(1000), "steam", false))),
        Owner::Free
    );
}

#[test]
fn big_picture_by_command_line() {
    let m = Machine::new();
    let pad = m.real_pad();
    let vpad = m.steam_pad();
    let gamescope = m.proc_(P {
        pid: 900,
        ppid: 1,
        name: "gamescope",
        ..Default::default()
    });
    m.proc_(P {
        pid: 1000,
        ppid: gamescope,
        name: "steam",
        args: &["-tenfoot", "-steamos3"],
        holds: vec![pad.clone()],
        ..Default::default()
    });
    m.proc_(P {
        pid: 600,
        ppid: 1,
        name: "zen",
        holds: vec![pad.clone(), vpad.clone()],
        ..Default::default()
    });
    assert!(matches!(
        decide(&m, Some(&focus(7, Some(gamescope), "gamescope", true))),
        Owner::Game {
            pid: 1000,
            app_id: None,
            ..
        }
    ));
}

#[test]
fn mouse_only_game_is_still_a_game() {
    let m = Machine::new();
    let pad = m.real_pad();
    steam(&m, &pad, &[]);
    let gamescope = m.proc_(P {
        pid: 3000,
        ppid: 1000,
        name: "gamescope",
        ..Default::default()
    });
    let game = m.proc_(P {
        pid: 3002,
        ppid: gamescope,
        name: "SurrounDead.exe",
        env: &["STEAM_COMPAT_APP_ID=1645820"],
        ..Default::default()
    });
    // winedevice holds only the dongle's keyboard node, which is no pad.
    m.proc_(P {
        pid: 3003,
        ppid: gamescope,
        name: "winedevice.exe",
        env: &["STEAM_COMPAT_APP_ID=1645820"],
        holds: vec![m.dongle()],
        ..Default::default()
    });
    assert_eq!(
        decide(&m, Some(&focus(8, Some(gamescope), "gamescope", true))),
        Owner::Game {
            pid: game,
            app_id: Some("1645820".into()),
            window: Some(8)
        }
    );
}

#[test]
fn steam_helpers_with_app_id_zero_are_not_games() {
    let m = Machine::new();
    let pad = m.real_pad();
    steam(&m, &pad, &[]);
    let term = m.proc_(P {
        pid: 500,
        ppid: 1,
        name: "kitty",
        env: &["SteamAppId=0", "STEAM_COMPAT_APP_ID=0"],
        ..Default::default()
    });
    assert_eq!(
        decide(&m, Some(&focus(1, Some(term), "kitty", false))),
        Owner::Free
    );
}

#[test]
fn fullscreen_fallback_only_where_we_cant_look() {
    let m = Machine::new();
    let pad = m.real_pad();
    steam(&m, &pad, &[]);
    let mpv = m.proc_(P {
        pid: 800,
        ppid: 1,
        name: "mpv",
        ..Default::default()
    });
    // A fullscreen video we can look into is not a game.
    assert_eq!(decide(&m, Some(&focus(9, Some(mpv), "mpv", true))), Owner::Free);
    // No pid, or a pid we can't read: fullscreen counts.
    assert_eq!(
        decide(&m, Some(&focus(9, None, "x", true))),
        Owner::Fullscreen { window: 9 }
    );
    assert_eq!(
        decide(&m, Some(&focus(9, Some(4242), "x", true))),
        Owner::Fullscreen { window: 9 }
    );
    assert_eq!(decide(&m, Some(&focus(9, None, "x", false))), Owner::Free);
    // A Flatpak game.
    let fp = m.proc_(P {
        pid: 810,
        ppid: 1,
        name: "bwrap",
        cgroup: "0::/user.slice/user-1000.slice/user@1000.service/app.slice/app-flatpak-org.foo.Game-1.scope\n",
        ..Default::default()
    });
    assert_eq!(
        decide(&m, Some(&focus(10, Some(fp), "org.foo.Game", true))),
        Owner::Fullscreen { window: 10 }
    );
    // A gamescope window with nothing we recognise in it.
    let gs = m.proc_(P {
        pid: 820,
        ppid: 1,
        name: "gamescope",
        ..Default::default()
    });
    assert_eq!(
        decide(&m, Some(&focus(11, Some(gs), "gamescope", true))),
        Owner::Fullscreen { window: 11 }
    );
    assert_eq!(
        decide(&m, Some(&focus(11, Some(gs), "gamescope", false))),
        Owner::Free
    );
}

#[test]
fn games_and_ignore_lists() {
    let m = Machine::new();
    let pad = m.real_pad();
    let ra = m.proc_(P {
        pid: 850,
        ppid: 1,
        name: "retroarch",
        ..Default::default()
    });
    let f = focus(12, Some(ra), "org.libretro.RetroArch", false);
    assert_eq!(decide(&m, Some(&f)), Owner::Free);
    let mut r = rules();
    r.games = vec!["RetroArch".into()];
    assert!(matches!(
        check(&m.paths(), Some(&f), &r),
        Owner::Game { pid: 850, .. }
    ));
    // By window app id.
    r.games = vec!["org.libretro.RetroArch".into()];
    assert!(matches!(
        check(&m.paths(), Some(&f), &r),
        Owner::Game { pid: 850, .. }
    ));
    // A remapper holding every pad never counts.
    let ami = m.proc_(P {
        pid: 860,
        ppid: 1,
        name: "antimicrox",
        holds: vec![pad.clone()],
        ..Default::default()
    });
    assert_eq!(
        decide(&m, Some(&focus(13, Some(ami), "antimicrox", false))),
        Owner::Free
    );
    // The shell itself never counts.
    let me = m.proc_(P {
        pid: 1,
        ppid: 0,
        name: "hecate-shell",
        holds: vec![pad],
        ..Default::default()
    });
    assert_eq!(
        decide(&m, Some(&focus(14, Some(me), "hecate-shell", false))),
        Owner::Free
    );
}

#[test]
fn holders_are_listed_for_the_tester() {
    let m = Machine::new();
    let pad = m.real_pad();
    steam(&m, &pad, &[]);
    let holders = super::holders(&m.paths());
    assert_eq!(holders.len(), 1);
    assert_eq!(holders[0].name, "steam");
    assert_eq!(holders[0].node, pad);
}

/// Part 12's budget: owner scan ≤ 5 ms. A machine with 400 processes, 40 fds each.
#[test]
fn owner_scan_budget() {
    let m = Machine::new();
    let pad = m.real_pad();
    for i in 0..400 {
        let pid = 10_000 + i;
        m.proc_(P {
            pid,
            ppid: 1,
            name: "proc",
            ..Default::default()
        });
        let fd = m.proc().join(pid.to_string()).join("fd");
        for n in 1..40 {
            symlink(format!("/tmp/file{n}"), fd.join(n.to_string())).unwrap();
        }
    }
    let game = m.proc_(P {
        pid: 20_000,
        ppid: 1,
        name: "game",
        holds: vec![pad],
        ..Default::default()
    });
    let f = focus(1, Some(game), "game", true);
    let paths = m.paths();
    check(&paths, Some(&f), &rules());
    let started = std::time::Instant::now();
    let runs = 10;
    for _ in 0..runs {
        assert!(matches!(check(&paths, Some(&f), &rules()), Owner::Game { .. }));
    }
    let each = started.elapsed() / runs;
    eprintln!("owner check, 400 processes x 40 fds: {each:?}");
    // Debug builds on a shared CI runner are far slower than the release build the budget is for.
    let limit = if cfg!(debug_assertions) { 100 } else { 5 };
    assert!(each.as_millis() <= limit, "{each:?}");
}

// ── mode switch (part 3's table) ──

fn game() -> Owner {
    Owner::Game {
        pid: 5,
        app_id: None,
        window: Some(1),
    }
}

#[test]
fn mode_table() {
    let mut s = Switch::default();
    assert_eq!(s.mode(), Mode::Desktop);
    // desktop -> pad on a pad press with the owner Free
    assert_eq!(s.pad_input(&Owner::Free), Some(Mode::Pad));
    assert_eq!(s.pad_input(&Owner::Free), None);
    // pad -> desktop on pointer, touch
    assert_eq!(s.activity(Activity::Pointer, Instant::now()), Some(Mode::Desktop));
    s.pad_input(&Owner::Free);
    assert_eq!(s.activity(Activity::Touch, Instant::now()), Some(Mode::Desktop));
    // key press without a shell text field leaves
    s.pad_input(&Owner::Free);
    assert_eq!(
        s.activity(Activity::Keyboard, Instant::now()),
        Some(Mode::Desktop)
    );
    // key press into a shell text field stays
    s.pad_input(&Owner::Free);
    s.set_text_field(true);
    assert_eq!(s.activity(Activity::Keyboard, Instant::now()), None);
    assert_eq!(s.mode(), Mode::Pad);
    // but the mouse still leaves
    assert_eq!(s.activity(Activity::Pointer, Instant::now()), Some(Mode::Desktop));
    s.set_text_field(false);
    // activity in the desktop changes nothing
    assert_eq!(s.activity(Activity::Keyboard, Instant::now()), None);
    // pad or desktop -> game when the owner is a game or the fallback
    assert_eq!(s.owner(&game()), Some(Mode::Game));
    s.owner(&Owner::Free);
    s.pad_input(&Owner::Free);
    assert_eq!(s.owner(&Owner::Fullscreen { window: 1 }), Some(Mode::Game));
    // game: pad presses do nothing while the game is focused
    assert_eq!(s.pad_input(&game()), None);
    assert_eq!(s.mode(), Mode::Game);
    // game -> desktop when it is Free again, and the next press enters pad mode
    assert_eq!(s.owner(&Owner::Free), Some(Mode::Desktop));
    assert_eq!(s.pad_input(&Owner::Free), Some(Mode::Pad));
    // a press whose fresh check finds a game goes to Game, not Pad
    let mut s = Switch::default();
    assert_eq!(s.pad_input(&game()), Some(Mode::Game));
    // leaving pad mode when the config turns it off or the last pad goes
    let mut s = Switch::default();
    s.pad_input(&Owner::Free);
    assert_eq!(s.leave_pad(), Some(Mode::Desktop));
    assert_eq!(s.leave_pad(), None);
}

#[test]
fn pad_echo_stays_in_pad_mode() {
    // Steam's desktop configuration types Enter and moves the pointer for the pad: that echo
    // must not leave the gamepad mode the same press entered.
    let t = Instant::now();
    let mut s = Switch::default();
    s.pad_seen(t);
    assert_eq!(s.pad_input(&Owner::Free), Some(Mode::Pad));
    assert_eq!(
        s.activity(Activity::Keyboard, t + Duration::from_millis(20)),
        None
    );
    assert_eq!(
        s.activity(Activity::Pointer, t + Duration::from_millis(250)),
        None
    );
    // touch is never the pad's
    assert_eq!(
        s.activity(Activity::Touch, t + Duration::from_millis(20)),
        Some(Mode::Desktop)
    );
    // once the pad is quiet, the keyboard leaves again
    s.pad_input(&Owner::Free);
    assert_eq!(
        s.activity(Activity::Keyboard, t + super::mode::ECHO),
        Some(Mode::Desktop)
    );
    // and the pointer too
    s.pad_seen(t + Duration::from_secs(1));
    s.pad_input(&Owner::Free);
    assert_eq!(
        s.activity(Activity::Pointer, t + Duration::from_secs(2)),
        Some(Mode::Desktop)
    );
}

#[test]
fn input_activity_lines() {
    assert_eq!(
        activity::parse(r#"{"InputActivity":{"source":"keyboard"}}"#),
        Some(Activity::Keyboard)
    );
    assert_eq!(
        activity::parse(r#"{"InputActivity":{"source":"pointer"}}"#),
        Some(Activity::Pointer)
    );
    assert_eq!(
        activity::parse(r#"{"InputActivity":{"source":"touch"}}"#),
        Some(Activity::Touch)
    );
    assert_eq!(activity::parse(r#"{"WindowFocusChanged":{"id":1}}"#), None);
    assert_eq!(activity::parse("garbage"), None);
}

// ── pads ──

fn raw(id: usize, name: &str, vendor: u16, product: u16) -> RawPad {
    RawPad {
        id: PadId(id),
        name: name.into(),
        os_name: name.into(),
        vendor,
        product,
        battery: Battery::Unknown,
        rumble: true,
        hw: Default::default(),
    }
}

#[test]
fn pads_get_nodes_players_and_kinds() {
    let m = Machine::new();
    m.real_pad();
    m.steam_pad();
    let nodes = nodes::scan(&m.paths().roots);
    let r = vec![
        raw(0, "Generic X-Box pad", 0x3537, 0x103e),
        raw(1, "Microsoft X-Box 360 pad 0", 0x28de, 0x11ff),
    ];
    let pads = pads::assemble(&r, &nodes, &[]);
    assert_eq!(pads[0].player, 1);
    assert_eq!(pads[1].player, 2);
    assert_eq!(
        pads[0].event_node(),
        Some(m.dev().join("input/event30").as_path())
    );
    assert_eq!(pads[0].connection, Connection::Wired);
    assert_eq!(pads[0].kind, Kind::X360);
    assert!(!pads[0].steam_virtual);
    assert!(pads[1].steam_virtual);
    assert_eq!(pads[1].connection, Connection::Virtual);
    // Player numbers stay; a newcomer takes the lowest free one.
    let r2 = vec![r[1].clone(), raw(2, "Xbox Wireless Controller", 0x045e, 0x0b13)];
    let pads2 = pads::assemble(&r2, &nodes, &pads);
    let players: BTreeMap<usize, u8> = pads2.iter().map(|p| (p.id.0, p.player)).collect();
    assert_eq!(players, BTreeMap::from([(1, 2), (2, 1)]));
    assert_eq!(pads2[1].kind, Kind::One);
    assert!(pads2[1].nodes.is_empty());
}

#[test]
fn gilrs_mapping_flips_y() {
    use super::pads::{Axis, Button};
    assert_eq!(
        pads::axis(gilrs::Axis::LeftStickY, 1.0),
        Some((Axis::LeftY, -1.0))
    );
    assert_eq!(
        pads::axis(gilrs::Axis::RightStickX, 0.5),
        Some((Axis::RightX, 0.5))
    );
    assert_eq!(pads::button(gilrs::Button::Select), Some(Button::View));
    assert_eq!(pads::button(gilrs::Button::Start), Some(Button::Menu));
    assert_eq!(pads::button(gilrs::Button::South), Some(Button::A));
    assert_eq!(pads::button(gilrs::Button::North), Some(Button::Y));
}

/// What gilrs knows of a pad, for the map both readers share.
#[test]
fn hardware_from_gilrs() {
    use crate::panels::gamepad::menu::button::Button as B;
    use gilrs::Button as G;
    const KEY: u32 = 1 << 16;
    const ABS: u32 = 3 << 16;
    let ps4 = |b| match b {
        G::South => Some(KEY | 0x130),
        G::North => Some(KEY | 0x133),
        G::LeftTrigger2 => Some(ABS | 0x02),
        G::DPadUp => Some(ABS | 0x11),
        _ => None,
    };
    let hw = pads::hardware(ps4, true, false);
    assert!(hw.hat, "a D-pad on ABS_HAT0Y is a hat");
    let sdl = hw.sdl.unwrap();
    assert_eq!(sdl.keys, [(0x130, B::A), (0x133, B::Y)].into());
    assert_eq!(sdl.named, [B::A, B::Y, B::LT, B::Up].into());
    // gilrs's own defaults say nothing the shell's don't
    let hw = pads::hardware(ps4, false, true);
    assert_eq!(hw.sdl, None);
    assert!(hw.hat);
    assert!(!pads::hardware(|_| None, false, false).hat);
    assert_eq!(pads::key_code(KEY | 0x2c4), Some(0x2c4));
    assert_eq!(pads::key_code(ABS | 0x10), None);
}

#[test]
fn testpad_script_steps() {
    use super::pads::{Axis, Button};
    use testpad::Step;
    assert_eq!(
        testpad::parse_step("press A").unwrap(),
        Some(Step::Press(Button::A))
    );
    assert_eq!(
        testpad::parse_step("tap view 30").unwrap(),
        Some(Step::Tap(Button::View, 30))
    );
    assert_eq!(
        testpad::parse_step("axis lx -0.8").unwrap(),
        Some(Step::Axis(Axis::LeftX, -0.8))
    );
    assert_eq!(testpad::parse_step("  # note").unwrap(), None);
    assert!(testpad::parse_step("press z").is_err());
}

/// The real thing, where the machine allows it: a uinput pad, a stand-in game holding it.
/// Needs a writable `/dev/uinput` (the VM test has one; a container usually doesn't).
#[test]
fn uinput_pad_and_stand_in_game() {
    if fs::OpenOptions::new().write(true).open("/dev/uinput").is_err() {
        eprintln!("skipped: no writable /dev/uinput");
        return;
    }
    let pad = testpad::TestPad::new(testpad::Model::X360).unwrap();
    let roots = Roots {
        any_virtual: true,
        ..Roots::default()
    };
    let found = nodes::scan(&roots);
    assert!(found.iter().any(|n| n.event == pad.node()), "{found:?}");
    // target/<profile>/deps/<test> -> target/<profile>/hecate-testpad
    let exe = std::env::current_exe()
        .unwrap()
        .parent()
        .unwrap()
        .parent()
        .unwrap()
        .join("hecate-testpad");
    if !exe.exists() {
        eprintln!("skipped: build hecate-testpad first");
        return;
    }
    let mut child = std::process::Command::new(exe)
        .args([
            "hold",
            pad.node().to_str().unwrap(),
            "--app-id",
            "4242",
            "--",
            "sleep",
            "30",
        ])
        .spawn()
        .unwrap();
    std::thread::sleep(std::time::Duration::from_millis(300));
    let paths = Paths {
        roots,
        ..Paths::default()
    };
    let f = focus(1, Some(child.id() as i32), "game", true);
    let r = Rules {
        self_pid: std::process::id() as i32,
        ..rules()
    };
    let o = check(&paths, Some(&f), &r);
    let _ = child.kill();
    let _ = child.wait();
    assert_eq!(
        o,
        Owner::Game {
            pid: child.id() as i32,
            app_id: Some("4242".into()),
            window: Some(1)
        }
    );
}

/// The service starts with no pads and no hecate (gilrs finds nothing in a container), takes
/// commands, and stays out of gamepad mode.
#[test]
fn blocked_pad_never_enters_pad_mode() {
    // N18 #2: the lock (or the polkit dialog) leaves pad mode and keeps it off
    let mut s = Switch::default();
    s.pad_input(&Owner::Free);
    assert_eq!(s.mode(), Mode::Pad);
    assert_eq!(s.set_blocked(true), Some(Mode::Desktop));
    assert_eq!(s.pad_input(&Owner::Free), None);
    assert_eq!(s.pad_input(&Owner::Free), None);
    assert_eq!(s.mode(), Mode::Desktop);
    // a game taking the pad still counts (shell actions over it check the lock themselves)
    assert_eq!(s.owner(&game()), Some(Mode::Game));
    assert_eq!(s.owner(&Owner::Free), Some(Mode::Desktop));
    assert_eq!(s.pad_input(&Owner::Free), None);
    // unblocked: the next press enters pad mode again
    assert_eq!(s.set_blocked(false), None);
    assert_eq!(s.pad_input(&Owner::Free), Some(Mode::Pad));
    // blocking out of the desktop changes nothing
    let mut s = Switch::default();
    assert_eq!(s.set_blocked(true), None);
    assert!(s.blocked());
}

#[test]
fn blockers_are_counted() {
    // the lock and the polkit dialog block on their own; the pad is free once both let go. On a
    // list of its own: other tests block the pad for real at the same time.
    let mut list = Vec::new();
    let mut count = |who, on| super::count_blocker(&mut list, who, on);
    assert_eq!(count("a", true), (false, true));
    assert_eq!(count("b", true), (true, true));
    assert_eq!(count("a", true), (true, true));
    assert_eq!(count("a", false), (true, true));
    assert_eq!(count("a", false), (true, true));
    assert_eq!(count("b", false), (true, false));
    assert_eq!(count("b", false), (false, false));
}

/// The lock's screen has the pad while the lock alone blocks it: never under a dialog, and never
/// the end of a press it did not see begin.
#[test]
fn the_lock_gets_whole_presses_whatever_else_is_open() {
    use super::{Button, Input, LockPad, PadEvent, the_lock_has_it};
    // a dialog that is open is behind the lock, and can't be answered from there
    for (blockers, has) in [
        (&["lock"][..], true),
        (&["lock", "polkit"], true),
        (&["polkit", "lock"], true),
        (&["polkit"], false),
        (&[], false),
    ] {
        assert_eq!(the_lock_has_it(blockers), has, "{blockers:?}");
    }
    let ev = |input| PadEvent {
        pad: PadId(1),
        input,
        at: std::time::Instant::now(),
    };
    let mut pad = LockPad::default();
    let mut passes = |input, open| pad.pass(ev(input), open).is_some();
    assert!(
        !passes(Input::Released(Button::A), true),
        "pressed before the lock"
    );
    assert!(passes(Input::Pressed(Button::A), true));
    assert!(passes(Input::Axis(super::Axis::LeftX, 1.), true));
    assert!(passes(Input::Released(Button::A), true));
    assert!(passes(Input::Pressed(Button::A), true));
    assert!(!passes(Input::Axis(super::Axis::LeftX, 0.), false), "unlocked");
    assert!(!passes(Input::Released(Button::A), true), "a press from before");
}

/// Everything else that takes the pad goes through `events`, which is silent under the lock.
#[test]
fn only_the_lock_and_login_screens_listen_to_the_lock_s_pad() {
    fn walk(dir: &std::path::Path, out: &mut Vec<PathBuf>) {
        for e in std::fs::read_dir(dir).unwrap().flatten() {
            let p = e.path();
            if p.is_dir() {
                walk(&p, out);
            } else if p.extension().is_some_and(|x| x == "rs") {
                out.push(p);
            }
        }
    }
    let src = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let mut files = Vec::new();
    walk(&src, &mut files);
    let named: Vec<_> = files
        .iter()
        .filter(|f| std::fs::read_to_string(f).unwrap().contains("lock_events"))
        .map(|f| f.strip_prefix(&src).unwrap())
        .filter(|f| !f.starts_with("services/gamepad") && !f.starts_with("panels/lock"))
        .collect();
    assert!(named.is_empty(), "{named:?}");
}

#[test]
fn service_runs_without_pads() {
    use super::{Command, Gamepad, State};
    use crate::services::Handle;
    let h = Handle::<Gamepad>::get();
    let rt = crate::services::hub::runtime();
    let ready = rt.block_on(h.wait_for(std::time::Duration::from_secs(5), |s: &State| {
        s.status != crate::services::Status::Starting
    }));
    assert!(ready.is_some(), "{:?}", h.state());
    h.send(Command::TextField(true));
    let s = rt.block_on(h.wait_for(std::time::Duration::from_secs(2), |s: &State| s.text_field));
    assert!(s.is_some());
    assert_eq!(super::mode(), Mode::Desktop);
    assert_eq!(h.state().owner, Owner::Free);
    assert!(h.state().enabled);
}

/// Steam's pad is not listened to once a real one is there, so a button's release would never come.
#[tokio::test]
async fn a_real_pad_lets_go_of_what_steams_held() {
    use super::Run;
    use crate::config::Config;
    use crate::services::hub::{Io, Publisher};
    use tokio::sync::{mpsc, watch};

    let config = Arc::new(Config::default());
    let (state, _state) = watch::channel(Arc::new(super::State::default()));
    let (_commands, commands) = mpsc::unbounded_channel();
    let (_config, config_rx) = watch::channel(config.clone());
    let io = Io {
        state: Publisher::new(state),
        commands,
        config: config_rx,
    };
    let mut r = Run::new(io, config, Machine::new().paths());
    let steam = raw(1, "Steam", 0x28de, 0x11ff);
    let real = raw(2, "Pad", 0x7777, 1);
    // `pads_changed`, without the shell-wide bus and block the other tests use
    let change = |r: &mut Run, raw: &[RawPad]| {
        let before = std::mem::take(&mut r.pads);
        r.pads = pads::assemble(raw, &[], &before);
        let gone = r.let_go_of_unheard(&before);
        gone.iter().map(|ev| (ev.pad, ev.input)).collect::<Vec<_>>()
    };
    let press = |r: &mut Run, id| {
        r.filter.button(
            PadId(id),
            super::filter::menu_button(Button::A),
            true,
            Instant::now(),
        )
    };
    let up = |id| (PadId(id), super::Input::Released(Button::A));
    change(&mut r, std::slice::from_ref(&steam));
    press(&mut r, 1);
    let both = [steam.clone(), real];
    assert_eq!(change(&mut r, &both), [up(1)]);
    assert!(!r.heard(&r.pads[0]) && r.heard(&r.pads[1]));
    // Steam's is heard again when the real one is gone, and that one lets go too
    press(&mut r, 2);
    assert_eq!(change(&mut r, &both), [], "nothing changed");
    assert_eq!(change(&mut r, &[steam]), [up(2)]);
    assert!(r.heard(&r.pads[0]));
}

#[test]
fn state_json_for_the_vm_test() {
    let s = super::State {
        mode: Mode::Game,
        owner: Owner::Game {
            pid: 42,
            app_id: Some("504230".into()),
            window: Some(7),
        },
        route_apps: vec![7, 9],
        routed_to: Some(9),
        ..Default::default()
    };
    let v = super::target::to_json(&s);
    assert_eq!(v["route"]["apps"], serde_json::json!([7, 9]));
    assert_eq!(v["route"]["to"], 9);
    assert_eq!(v["mode"], "game");
    assert_eq!(v["owner"]["kind"], "game");
    assert_eq!(v["owner"]["pid"], 42);
    assert_eq!(v["owner"]["app_id"], "504230");
    assert!(v["last_check_us"].is_u64());
}

/// Plan part 3: pad input counts as activity for idle (any button, any axis past the dead
/// zone, triggers included), stick drift doesn't.
#[test]
fn pad_input_counts_as_activity() {
    use super::{Axis, Button, Input, counts_as_activity};
    assert!(counts_as_activity(&Input::Pressed(Button::A), 0.2));
    assert!(counts_as_activity(&Input::Released(Button::A), 0.2));
    assert!(
        counts_as_activity(&Input::Axis(Axis::LT, 0.8), 0.2),
        "the throttle"
    );
    assert!(counts_as_activity(&Input::Axis(Axis::LeftX, -0.5), 0.2));
    assert!(!counts_as_activity(&Input::Axis(Axis::LeftX, 0.05), 0.2), "drift");
}

#[test]
fn a_hat_back_at_the_centre_releases_its_arm() {
    use super::pads::{Button, Input};
    use gilrs::Axis as G;
    let mut x = None;
    assert_eq!(
        pads::hat(&mut x, G::DPadX, 1.),
        vec![Input::Pressed(Button::Right)]
    );
    assert!(pads::hat(&mut x, G::DPadX, 1.).is_empty());
    assert_eq!(
        pads::hat(&mut x, G::DPadX, 0.),
        vec![Input::Released(Button::Right)]
    );
    assert_eq!(x, None);
    assert!(pads::hat(&mut x, G::DPadX, 0.).is_empty());
    // straight across without passing the centre
    pads::hat(&mut x, G::DPadX, -1.);
    assert_eq!(
        pads::hat(&mut x, G::DPadX, 1.),
        vec![Input::Released(Button::Left), Input::Pressed(Button::Right)]
    );
    // gilrs reports a hat's up as positive
    let mut y = None;
    assert_eq!(pads::hat(&mut y, G::DPadY, 1.), vec![Input::Pressed(Button::Up)]);
    assert_eq!(pads::hat(&mut y, G::DPadY, 0.), vec![Input::Released(Button::Up)]);
    assert!(pads::hat(&mut y, G::LeftStickX, 1.).is_empty());
}

#[test]
fn state_json_lists_the_held_buttons() {
    let v = super::target::to_json(&super::State::default());
    assert!(v["held"].is_array());
}

/// The D-pad comes up again through gilrs: xpad (and every XInput dongle) reports it as a hat,
/// and the release at the centre once went missing, so the kit repeated the direction for ever.
/// Needs a writable `/dev/uinput`, like [`uinput_pad_and_stand_in_game`].
#[test]
fn uinput_dpad_hat_press_and_release() {
    use super::pads::{Button, FromPads, RawInput};
    use std::time::{Duration, Instant};

    if fs::OpenOptions::new().write(true).open("/dev/uinput").is_err() {
        eprintln!("skipped: no writable /dev/uinput");
        return;
    }
    let mut pad = testpad::TestPad::new(testpad::Model::X360).unwrap();
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    pads::spawn(tx);
    let next = |rx: &mut tokio::sync::mpsc::UnboundedReceiver<FromPads>, until: Instant| loop {
        match rx.try_recv() {
            Ok(m) => return Some(m),
            Err(tokio::sync::mpsc::error::TryRecvError::Empty) if Instant::now() < until => {
                std::thread::sleep(Duration::from_millis(5))
            }
            Err(_) => return None,
        }
    };
    // wait for gilrs to list the pad
    let until = Instant::now() + Duration::from_secs(5);
    let id = loop {
        match next(&mut rx, until) {
            Some(FromPads::Pads(p)) => {
                if let Some(r) = p.iter().find(|r| r.vendor == 0x045e && r.product == 0x028e) {
                    break r.id;
                }
            }
            Some(_) => {}
            None => panic!("gilrs never listed the uinput pad"),
        }
    };
    for b in [Button::Down, Button::Right, Button::Up, Button::Left] {
        pad.press(b).unwrap();
        std::thread::sleep(Duration::from_millis(60));
        pad.release(b).unwrap();
        let mut got = Vec::new();
        let until = Instant::now() + Duration::from_secs(2);
        while got.len() < 2 {
            match next(&mut rx, until) {
                Some(FromPads::Input(ev)) if ev.pad == id => got.push(ev.input),
                Some(_) => {}
                None => break,
            }
        }
        // no key code: it is a hat, whatever code gilrs's filter gives it
        let is = |pressed| RawInput::Button {
            code: None,
            name: Some(b),
            pressed,
        };
        assert_eq!(got, vec![is(true), is(false)], "{b:?}");
    }
}

/// The pad threads wait for something to happen, they don't look every 50 ms
/// (pad-threads-wake-without-a-pad). Counts how often each one woke in a second; a machine whose
/// udev can't be watched has none to count.
#[test]
fn the_pad_threads_sleep_without_a_pad() {
    use std::collections::BTreeMap;
    use std::time::Duration;

    /// Thread id -> times it went to sleep, for the pad threads of this process.
    fn sleeps() -> BTreeMap<String, u64> {
        let mut out = BTreeMap::new();
        for task in std::fs::read_dir("/proc/self/task").unwrap().flatten() {
            let read = |f: &str| std::fs::read_to_string(task.path().join(f)).unwrap_or_default();
            if !matches!(read("comm").trim(), "hecate-pads" | "gilrs") {
                continue;
            }
            if let Some(n) = read("status")
                .lines()
                .find_map(|l| l.strip_prefix("voluntary_ctxt_switches:")?.trim().parse().ok())
            {
                out.insert(task.file_name().to_string_lossy().into_owned(), n);
            }
        }
        out
    }

    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    pads::spawn(tx);
    // the first list comes once gilrs is up
    assert!(rx.blocking_recv().is_some());
    std::thread::sleep(Duration::from_millis(300));
    let before = sleeps();
    std::thread::sleep(Duration::from_secs(1));
    for (thread, n) in sleeps() {
        let woke = n - before.get(&thread).copied().unwrap_or(n);
        assert!(woke < 10, "pad thread {thread} woke {woke} times in a second");
    }
}

/// How long the pad thread waits: until the next battery check, or a while when there is no pad.
#[test]
fn the_pad_thread_waits_for_the_battery_check() {
    use std::time::Duration;
    let s = Duration::from_secs;
    assert_eq!(pads::wait(s(0)), pads::BATTERY);
    assert_eq!(pads::wait(s(12)), pads::BATTERY - s(12));
    assert!(!pads::wait(pads::BATTERY * 2).is_zero(), "never a busy loop");
}

#[test]
fn a_rumble_goes_to_the_pads_that_can() {
    let pad = |id: usize, rumble: bool, node: Option<&str>| pads::Pad {
        id: PadId(id),
        name: String::new(),
        kind: Kind::X360,
        connection: Connection::Wired,
        player: 1,
        battery: Battery::Unknown,
        vendor: 0,
        product: 0,
        nodes: node.map(PathBuf::from).into_iter().collect(),
        steam_virtual: false,
        rumble,
    };
    let all = [
        pad(0, true, Some("/dev/input/event3")),
        pad(1, false, Some("/dev/input/event4")),
        pad(2, true, Some("/dev/input/event5")),
        pad(3, true, None),
    ];
    let nodes = |id: Option<usize>| -> Vec<String> {
        pads::rumble_nodes(&all, id.map(PadId))
            .map(|p| p.display().to_string())
            .collect()
    };
    assert_eq!(nodes(None), ["/dev/input/event3", "/dev/input/event5"]);
    assert_eq!(nodes(Some(2)), ["/dev/input/event5"]);
    assert!(nodes(Some(1)).is_empty());
    assert!(nodes(Some(9)).is_empty());
}

/// While a game is played every stick report comes through: it must not read all of `/proc`
/// each time.
#[test]
fn a_game_is_not_checked_on_every_input() {
    let t = Instant::now();
    assert!(super::check_for_input(Mode::Desktop, Some(t), t));
    assert!(!super::check_for_input(Mode::Pad, None, t));
    assert!(super::check_for_input(Mode::Game, None, t));
    assert!(!super::check_for_input(
        Mode::Game,
        Some(t),
        t + Duration::from_millis(20)
    ));
    assert!(super::check_for_input(Mode::Game, Some(t), t + super::GAME_CHECK));
}

/// A release may be among the events a slow listener missed: everything it saw go down, and
/// every axis it saw leave the middle, comes back to rest.
#[tokio::test]
async fn a_listener_that_fell_behind_lets_go_of_everything() {
    let (tx, rx) = tokio::sync::broadcast::channel(8);
    let mut rx = super::Listener::new(rx);
    let ev = |pad, input| super::PadEvent {
        pad: PadId(pad),
        input,
        at: Instant::now(),
    };
    use super::Axis;
    use super::Input::{Axis as Moved, Pressed, Released};
    for (pad, input) in [
        (0, Pressed(Button::A)),
        (1, Pressed(Button::Down)),
        (1, Moved(Axis::LeftX, 0.9)),
    ] {
        tx.send(ev(pad, input)).unwrap();
        assert_eq!(rx.next().await.unwrap().input, input);
    }
    for _ in 0..9 {
        tx.send(ev(0, Pressed(Button::B))).unwrap();
    }
    let mut got = Vec::new();
    for _ in 0..3 {
        let e = rx.next().await.unwrap();
        got.push((e.pad, e.input));
    }
    assert_eq!(
        got,
        [
            (PadId(0), Released(Button::A)),
            (PadId(1), Released(Button::Down)),
            (PadId(1), Moved(Axis::LeftX, 0.0)),
        ]
    );
    assert_eq!(rx.next().await.unwrap().input, Pressed(Button::B));
}
