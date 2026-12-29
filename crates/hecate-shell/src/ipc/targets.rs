//! The shell's IPC targets, with every function's arguments and return type. The names and
//! signatures are the ones `qs ipc show` listed on the QML shell (the binds and hecate-greetd
//! call them), every one of them: the eight N15 dropped (`airpods`, `cider`,
//! `cliphistService`, `icloudDrive`, `icloudPhotos`, `screenTranslator`, `wallpaperSelector`,
//! `wallpapers`) came back with their ports (N22).
//!
//! `panel` is the name (see [`crate::core::panels`]) of the panel that answers the target;
//! `None` marks a service target, answered by whichever service registers it.

/// An argument's type, as Quickshell's IPC types it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Ty {
    Str,
    Int,
    Bool,
}

/// One function of a target.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Function {
    pub name: &'static str,
    pub args: &'static [(&'static str, Ty)],
    /// `None` is `void`.
    pub returns: Option<Ty>,
    /// How many of the last `args` a call may leave out (`settings open [page]`).
    pub optional: usize,
    /// The answer comes when something happens, however long that takes. `hecate-shell msg`
    /// waits for it without a limit.
    pub late: bool,
}

/// One target.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Target {
    pub name: &'static str,
    pub panel: Option<&'static str>,
    pub functions: &'static [Function],
}

const fn f(name: &'static str) -> Function {
    Function {
        name,
        args: &[],
        returns: None,
        optional: 0,
        late: false,
    }
}

const fn fa(name: &'static str, args: &'static [(&'static str, Ty)]) -> Function {
    Function {
        name,
        args,
        returns: None,
        optional: 0,
        late: false,
    }
}

/// A function whose one argument may be left out.
const fn fo(name: &'static str, args: &'static [(&'static str, Ty)]) -> Function {
    Function {
        name,
        args,
        returns: None,
        optional: 1,
        late: false,
    }
}

const fn fr(name: &'static str, returns: Ty) -> Function {
    Function {
        name,
        args: &[],
        returns: Some(returns),
        optional: 0,
        late: false,
    }
}

use Ty::*;

const OPEN_CLOSE: &[Function] = &[f("toggle"), f("open"), f("close")];

/// Every target, sorted by name.
pub const TARGETS: &[Target] = &[
    Target {
        name: "airpods",
        panel: Some("apple"),
        functions: &[fr("status", Str), fa("noise", &[("mode", Str)])],
    },
    Target {
        name: "audio",
        panel: None,
        functions: &[f("increment"), f("decrement")],
    },
    Target {
        name: "bar",
        panel: Some("bar"),
        functions: OPEN_CLOSE,
    },
    Target {
        name: "brightness",
        panel: None,
        functions: &[f("increment"), f("decrement")],
    },
    Target {
        name: "cakeosUpdater",
        panel: Some("updater"),
        functions: &[f("open")],
    },
    Target {
        name: "cider",
        panel: Some("apple"),
        functions: &[f("addToLibrary"), fr("status", Str)],
    },
    Target {
        name: "claudeAsk",
        panel: Some("claudeAsk"),
        functions: &[
            f("toggle"),
            f("open"),
            f("close"),
            fa("ask", &[("text", Str)]),
            fa("region", &[("path", Str), ("width", Int), ("height", Int)]),
        ],
    },
    Target {
        name: "claudeSessions",
        panel: Some("claudeSessions"),
        functions: OPEN_CLOSE,
    },
    Target {
        name: "clipboard",
        panel: Some("reliquary"),
        functions: OPEN_CLOSE,
    },
    Target {
        name: "cliphistService",
        panel: Some("launcher"),
        functions: &[f("update")],
    },
    Target {
        name: "devices",
        panel: Some("devices"),
        functions: OPEN_CLOSE,
    },
    Target {
        name: "equalizer",
        panel: Some("eq"),
        functions: OPEN_CLOSE,
    },
    Target {
        name: "gameMode",
        panel: Some("quick"),
        functions: &[f("toggle"), f("enable"), f("disable"), fr("isOn", Bool)],
    },
    Target {
        name: "gamepad",
        panel: Some("gamepad"),
        functions: &[
            fr("state", Str),
            f("recheck"),
            // answered with the mode (`desktop`, `pad`, `game`) once it is another one than `not`
            Function {
                returns: Some(Str),
                late: true,
                ..fa("waitMode", &[("not", Str)])
            },
        ],
    },
    Target {
        name: "icloudDrive",
        panel: Some("apple"),
        functions: &[f("mount"), f("unmount"), fr("status", Str)],
    },
    Target {
        name: "icloudPhotos",
        panel: Some("wallpapers"),
        functions: &[f("next"), f("sync"), fr("status", Str)],
    },
    Target {
        name: "keys",
        panel: Some("keys"),
        functions: OPEN_CLOSE,
    },
    Target {
        name: "lens",
        panel: Some("lens"),
        // `capturing` opens on the window that lists who is looking (the bar's capture mark)
        functions: &[f("toggle"), f("open"), f("close"), f("capturing")],
    },
    Target {
        name: "lock",
        panel: Some("lock"),
        functions: &[f("activate"), f("focus")],
    },
    Target {
        name: "mediaControls",
        panel: Some("media"),
        functions: OPEN_CLOSE,
    },
    Target {
        name: "mpris",
        panel: None,
        functions: &[f("pauseAll"), f("playPause"), f("previous"), f("next")],
    },
    Target {
        name: "osdVolume",
        panel: Some("osd"),
        functions: &[f("trigger"), f("hide"), f("toggle")],
    },
    // Crossroads' questions: the core routes them to panels by kind (`core::portal`).
    // the pad's on-screen keyboard for other programs (W2)
    Target {
        name: "osk",
        panel: Some("osk"),
        // `terminal` opens it with the keys a terminal needs
        functions: &[f("toggle"), f("open"), f("close"), f("terminal")],
    },
    Target {
        name: "portal",
        panel: None,
        functions: &[
            // waits for the person
            Function {
                returns: Some(Str),
                late: true,
                ..fa("ask", &[("question", Str)])
            },
            fa("update", &[("id", Str), ("changes", Str)]),
            fa("close", &[("id", Str)]),
        ],
    },
    Target {
        name: "quickPanel",
        panel: Some("quick"),
        functions: &[fa("list", &[("name", Str)]), fa("tab", &[("name", Str)])],
    },
    Target {
        name: "recorder",
        panel: Some("recorder"),
        functions: &[
            fr("status", Str),
            f("toggle"),
            f("start"),
            f("stop"),
            f("pause"),
            f("save"),
        ],
    },
    Target {
        name: "region",
        panel: Some("region"),
        functions: &[
            f("screenshot"),
            f("search"),
            f("ocr"),
            f("ask"),
            f("translate"),
            f("pick"),
            f("record"),
            f("recordWithSound"),
            f("recordRegion"),
        ],
    },
    Target {
        name: "restart",
        panel: Some("restart"),
        functions: &[f("ask"), f("close")],
    },
    Target {
        name: "screenTranslator",
        panel: Some("screenTranslator"),
        functions: &[f("translate")],
    },
    Target {
        name: "search",
        panel: Some("launcher"),
        functions: &[
            f("toggle"),
            f("close"),
            f("open"),
            fa("query", &[("text", Str)]),
            f("clipboardToggle"),
            f("emojiToggle"),
        ],
    },
    Target {
        name: "session",
        panel: Some("session"),
        functions: OPEN_CLOSE,
    },
    Target {
        name: "settings",
        panel: Some("settings"),
        // `open network`: the dashboard on a page (Ley's desktop entry); `page` is the old name
        functions: &[
            f("toggle"),
            fo("open", &[("page", Str)]),
            f("close"),
            fa("page", &[("id", Str)]),
        ],
    },
    Target {
        name: "shortcut",
        panel: None,
        functions: &[
            fa("press", &[("name", Str)]),
            fa("release", &[("name", Str)]),
            fa("trigger", &[("name", Str)]),
            fr("list", Str),
        ],
    },
    Target {
        name: "sidebarRight",
        panel: Some("quick"),
        functions: OPEN_CLOSE,
    },
    Target {
        name: "wallpaperSelector",
        panel: Some("wallpapers"),
        functions: &[f("toggle"), f("random")],
    },
    Target {
        name: "wallpapers",
        panel: Some("wallpapers"),
        functions: &[
            fa("apply", &[("path", Str)]),
            fa("setSortMode", &[("mode", Str)]),
            fa("moveWallpaper", &[("fromIndex", Int), ("toIndex", Int)]),
        ],
    },
    Target {
        name: "wisp",
        panel: Some("wisp"),
        functions: OPEN_CLOSE,
    },
];

pub fn target(name: &str) -> Option<&'static Target> {
    TARGETS.iter().find(|t| t.name == name)
}

impl Target {
    pub fn function(&self, name: &str) -> Option<&'static Function> {
        self.functions.iter().find(|f| f.name == name)
    }
}

impl Ty {
    pub fn name(self) -> &'static str {
        match self {
            Str => "string",
            Int => "int",
            Bool => "bool",
        }
    }
}

impl std::fmt::Display for Function {
    /// `qs ipc show`'s form: `function name(arg: type): type`.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "function {}(", self.name)?;
        for (i, (name, ty)) in self.args.iter().enumerate() {
            if i > 0 {
                write!(f, ", ")?;
            }
            let optional = if i >= self.args.len() - self.optional {
                "?"
            } else {
                ""
            };
            write!(f, "{name}{optional}: {}", ty.name())?;
        }
        write!(f, "): {}", self.returns.map_or("void", Ty::name))
    }
}
