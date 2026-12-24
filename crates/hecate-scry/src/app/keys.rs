//! Scry's keys: the commands a keymap can run, typed, and the keymap itself (yazi's
//! `keymap.toml` format through `hecate-keys`, the same files and matching as Satchel).
//!
//! A chord's `run` is parsed into a [`Command`] when the keymap is built; one whose command
//! doesn't parse is listed in the help with the reason instead of being bound.

use std::path::{Path, PathBuf};

use haiiro_iced::iced::keyboard::{self, key::Named};
use hecate_keys::{Action, CommandSet, Key, KeyCode, Keymap, Loader, Mods, Support};

/// The keys Scry starts with.
pub const DEFAULT_KEYMAP: &str = include_str!("keys.toml");

/// The sections Scry has commands for.
pub const SECTIONS: &[&str] = &["scry", "media", "font", "gallery", "prompt"];

/// Where `arrow` goes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Arrow {
    By(i64),
    Up,
    Down,
    PageUp,
    PageDown,
    Top,
    Bottom,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Speed {
    Down,
    Up,
    Reset,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Track {
    Audio,
    Sub,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PromptMove {
    By(i64),
    Start,
    End,
}

/// What a chord does.
#[derive(Debug, Clone, PartialEq)]
pub enum Command {
    Quit,
    Escape,
    Help,
    Arrow(Arrow),
    Zoom(i32),
    /// `fit`, or with `--toggle` fit and 1:1 in turn.
    Fit {
        toggle: bool,
    },
    Actual,
    Pan(f32, f32),
    Rotate(i32),
    Flip {
        horizontal: bool,
    },
    /// `None` cycles.
    Background(Option<hecate_preview::widget::Background>),
    Dither,
    Path,
    Play,
    Pause,
    Info,
    Fullscreen,
    Gallery,
    Slideshow,
    CopyPath,
    Yank,
    Remove,
    OpenWith,
    Reveal,
    // media
    Seek {
        seconds: f64,
        absolute: bool,
    },
    Chapter(i64),
    Speed(Speed),
    AbLoop {
        b: bool,
    },
    Volume(f64),
    Mute,
    Track(Track),
    Screenshot,
    Shuffle,
    Repeat,
    // font
    /// Type your own sample line.
    Sample,
    /// Every glyph in the file, or back to the samples.
    Glyphs,
    // gallery
    Open,
    Toggle,
    ToggleAll {
        on: Option<bool>,
    },
    Filter,
    /// Everything, pictures, video, audio: `None` cycles.
    Show(Option<usize>),
    Size(i32),
    Rename,
    // prompt
    Close {
        submit: bool,
    },
    Backspace {
        under: bool,
    },
    Move(PromptMove),
    KillToStart,
}

/// Why a command doesn't parse.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CommandError {
    Unknown,
    Invalid(String),
}

fn int(a: &Action, i: usize) -> Result<i64, CommandError> {
    a.arg(i)
        .and_then(|s| s.parse().ok())
        .ok_or_else(|| CommandError::Invalid(format!("{} needs a whole number", a.name)))
}

fn float(a: &Action, i: usize) -> Result<f64, CommandError> {
    a.arg(i)
        .and_then(|s| s.parse().ok())
        .ok_or_else(|| CommandError::Invalid(format!("{} needs a number", a.name)))
}

impl Command {
    /// The command `a` names in `section`.
    pub fn parse(section: &str, a: &Action) -> Result<Command, CommandError> {
        use Command as C;
        let common = match a.name.as_str() {
            "quit" => Some(C::Quit),
            "escape" => Some(C::Escape),
            "help" => Some(C::Help),
            "info" => Some(C::Info),
            "fullscreen" => Some(C::Fullscreen),
            "gallery" => Some(C::Gallery),
            "slideshow" => Some(C::Slideshow),
            "remove" => Some(C::Remove),
            "reveal" => Some(C::Reveal),
            "yank" => Some(C::Yank),
            "copy" => match a.arg(0) {
                Some("path") | None => Some(C::CopyPath),
                Some(other) => return Err(CommandError::Invalid(format!("copy {other}: scry copies paths"))),
            },
            "open" if a.flag("interactive") => Some(C::OpenWith),
            "arrow" => {
                let arrow = match a.arg(0) {
                    Some("top") => Arrow::Top,
                    Some("bot") | Some("bottom") => Arrow::Bottom,
                    Some("up") => Arrow::Up,
                    Some("down") => Arrow::Down,
                    Some("page-up") => Arrow::PageUp,
                    Some("page-down") => Arrow::PageDown,
                    _ => Arrow::By(int(a, 0)?),
                };
                Some(C::Arrow(arrow))
            }
            _ => None,
        };
        if section == "prompt" {
            return match a.name.as_str() {
                "close" => Ok(C::Close {
                    submit: a.flag("submit"),
                }),
                "backspace" => Ok(C::Backspace {
                    under: a.flag("under"),
                }),
                "move" => Ok(C::Move(match a.arg(0) {
                    Some("bol") => PromptMove::Start,
                    Some("eol") => PromptMove::End,
                    _ => PromptMove::By(int(a, 0)?),
                })),
                "kill" if a.arg(0) == Some("bol") => Ok(C::KillToStart),
                _ => Err(CommandError::Unknown),
            };
        }
        if let Some(c) = common {
            return Ok(c);
        }
        let viewer = matches!(section, "scry" | "media" | "font");
        let c = match (a.name.as_str(), section) {
            ("zoom", _) if viewer => C::Zoom(int(a, 0)?.signum() as i32),
            ("fit", _) if viewer => C::Fit {
                toggle: a.flag("toggle"),
            },
            ("actual", _) if viewer => C::Actual,
            ("pan", _) if viewer => C::Pan(float(a, 0)? as f32, float(a, 1)? as f32),
            ("rotate", _) if viewer => C::Rotate(int(a, 0)?.signum() as i32),
            ("flip", _) if viewer => C::Flip {
                horizontal: match a.arg(0) {
                    Some("h") | None => true,
                    Some("v") => false,
                    Some(o) => return Err(CommandError::Invalid(format!("flip {o}: h or v"))),
                },
            },
            ("background", _) if viewer => C::Background(match a.arg(0) {
                None | Some("next") => None,
                Some("black") => Some(hecate_preview::widget::Background::Black),
                Some("checker") => Some(hecate_preview::widget::Background::Checker),
                Some("haiiro") => Some(hecate_preview::widget::Background::Haiiro),
                Some(o) => return Err(CommandError::Invalid(format!("background {o}"))),
            }),
            ("dither", _) if viewer => C::Dither,
            ("path", _) if viewer => C::Path,
            ("play", _) if viewer => C::Play,
            ("pause", _) if viewer => C::Pause,
            ("seek", "media") => C::Seek {
                seconds: float(a, 0)?,
                absolute: a.flag("absolute"),
            },
            ("chapter", "media") => C::Chapter(int(a, 0)?.signum()),
            ("speed", "media") => C::Speed(match a.arg(0) {
                Some("down") => Speed::Down,
                Some("up") => Speed::Up,
                Some("reset") => Speed::Reset,
                _ => return Err(CommandError::Invalid("speed up, down or reset".into())),
            }),
            ("ab_loop", "media") => C::AbLoop {
                b: match a.arg(0) {
                    Some("a") => false,
                    Some("b") => true,
                    _ => return Err(CommandError::Invalid("ab_loop a or b".into())),
                },
            },
            ("volume", "media") => C::Volume(float(a, 0)?),
            ("mute", "media") => C::Mute,
            ("track", "media") => C::Track(match a.arg(0) {
                Some("audio") => Track::Audio,
                Some("sub") => Track::Sub,
                _ => return Err(CommandError::Invalid("track audio or sub".into())),
            }),
            ("screenshot", "media") => C::Screenshot,
            ("shuffle", "media") => C::Shuffle,
            ("repeat", "media") => C::Repeat,
            ("sample", "font") => C::Sample,
            ("glyphs", "font") => C::Glyphs,
            ("open", "gallery") => C::Open,
            ("toggle", "gallery") => C::Toggle,
            ("toggle_all", "gallery") => C::ToggleAll {
                on: match a.value("state") {
                    Some("on") => Some(true),
                    Some("off") => Some(false),
                    _ => None,
                },
            },
            ("filter", "gallery") => C::Filter,
            ("show", "gallery") => C::Show(match a.arg(0) {
                None | Some("next") => None,
                Some("everything") | Some("all") => Some(0),
                Some("pictures") => Some(1),
                Some("video") => Some(2),
                Some("audio") => Some(3),
                Some(o) => return Err(CommandError::Invalid(format!("show {o}"))),
            }),
            ("size", "gallery") => C::Size(int(a, 0)?.signum() as i32),
            ("rename", "gallery") => C::Rename,
            _ => return Err(CommandError::Unknown),
        };
        Ok(c)
    }
}

/// Tells `hecate-keys` which commands Scry has.
pub struct ScryCommands;

impl CommandSet for ScryCommands {
    fn support(&self, section: &str, action: &Action) -> Support {
        if !SECTIONS.contains(&section) {
            // Satchel's, the editor's: not ours to judge.
            return Support::Yes;
        }
        match Command::parse(section, action) {
            Ok(_) => Support::Yes,
            Err(CommandError::Unknown) => Support::Unknown,
            Err(CommandError::Invalid(why)) => Support::Invalid(why),
        }
    }
}

/// The user's keymap files, read in this order (later wins): Satchel's (one file can hold
/// every app's sections), then Scry's own.
pub fn keymap_files(config: &Path) -> Vec<PathBuf> {
    vec![
        config.join("hecate-satchel/keymap.toml"),
        config.join("hecate-scry/keymap.toml"),
    ]
}

/// The default keymap with the user's files on top. A missing file is skipped; one that can't
/// be read adds a diagnostic, and the keymap is still complete.
pub fn load(config: &Path) -> Keymap {
    let mut texts: Vec<(String, String)> = vec![("default".into(), DEFAULT_KEYMAP.into())];
    let mut unreadable = Vec::new();
    for path in keymap_files(config) {
        match std::fs::read_to_string(&path) {
            Ok(t) => texts.push((path.display().to_string(), t)),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => unreadable.push(format!("{}: {e}", path.display())),
        }
    }
    let mut loader = Loader::new(&ScryCommands);
    for (origin, text) in &texts {
        loader.add(origin, text);
    }
    let mut km = loader.build();
    km.push_diagnostics(unreadable.into_iter().map(|m| hecate_keys::Diagnostic {
        origin: "keymap".into(),
        section: String::new(),
        message: m,
    }));
    km
}

/// An iced key press as a `hecate-keys` key. `None` for a lone modifier and keys the format
/// has no name for. (The same rule as Scribe's and Satchel's.)
pub fn from_iced(key: &keyboard::Key, modified: &keyboard::Key, m: keyboard::Modifiers) -> Option<Key> {
    let mods = Mods {
        ctrl: m.control(),
        alt: m.alt(),
        shift: m.shift(),
        logo: m.logo(),
    };
    let code = match key.as_ref() {
        keyboard::Key::Named(n) => match n {
            Named::Escape => KeyCode::Esc,
            Named::Enter => KeyCode::Enter,
            Named::Tab => KeyCode::Tab,
            Named::Backspace => KeyCode::Backspace,
            Named::Delete => KeyCode::Delete,
            Named::Insert => KeyCode::Insert,
            Named::ArrowUp => KeyCode::Up,
            Named::ArrowDown => KeyCode::Down,
            Named::ArrowLeft => KeyCode::Left,
            Named::ArrowRight => KeyCode::Right,
            Named::Home => KeyCode::Home,
            Named::End => KeyCode::End,
            Named::PageUp => KeyCode::PageUp,
            Named::PageDown => KeyCode::PageDown,
            Named::Space => KeyCode::Char(' '),
            Named::F1 => KeyCode::F(1),
            Named::F2 => KeyCode::F(2),
            Named::F3 => KeyCode::F(3),
            Named::F4 => KeyCode::F(4),
            Named::F5 => KeyCode::F(5),
            Named::F6 => KeyCode::F(6),
            Named::F7 => KeyCode::F(7),
            Named::F8 => KeyCode::F(8),
            Named::F9 => KeyCode::F(9),
            Named::F10 => KeyCode::F(10),
            Named::F11 => KeyCode::F(11),
            Named::F12 => KeyCode::F(12),
            _ => return None,
        },
        keyboard::Key::Character(_) => {
            // The character with shift applied (`:` for shift+;), so the file's `:` matches.
            let s = match modified.as_ref() {
                keyboard::Key::Character(s) => s,
                _ => match key.as_ref() {
                    keyboard::Key::Character(s) => s,
                    _ => return None,
                },
            };
            let mut chars = s.chars();
            let c = chars.next()?;
            if chars.next().is_some() {
                return None;
            }
            KeyCode::Char(c)
        }
        keyboard::Key::Unidentified => return None,
    };
    Some(Key::new(code, mods))
}

#[cfg(test)]
mod tests {
    use super::*;
    use hecate_keys::{HelpState, Outcome};

    fn k(s: &str) -> Key {
        Key::parse(s).unwrap()
    }

    #[test]
    fn the_default_keymap_binds_every_chord() {
        let km = load(Path::new("/nonexistent"));
        assert!(km.diagnostics().is_empty(), "{:?}", km.diagnostics());
        for s in SECTIONS {
            for e in km.help(s) {
                assert_eq!(e.state, HelpState::Active, "{s}: {}", e.keys);
            }
        }
    }

    #[test]
    fn keys_reach_the_commands_the_boards_name() {
        let km = load(Path::new("/nonexistent"));
        let run = |section: &str, keys: &[&str]| -> Vec<Command> {
            let pressed: Vec<Key> = keys.iter().map(|s| k(s)).collect();
            match km.step(section, &pressed) {
                Outcome::Run(c) => c
                    .run
                    .iter()
                    .map(|a| Command::parse(section, a).unwrap())
                    .collect(),
                other => panic!("{section} {keys:?}: {other:?}"),
            }
        };
        assert_eq!(run("scry", &["l"]), [Command::Arrow(Arrow::By(1))]);
        assert_eq!(run("scry", &["D"]), [Command::Dither]);
        assert_eq!(run("scry", &["1"]), [Command::Actual]);
        assert_eq!(run("media", &["<Space>"]), [Command::Pause]);
        assert_eq!(
            run("media", &["l"]),
            [Command::Seek {
                seconds: 5.0,
                absolute: false
            }]
        );
        assert_eq!(run("media", &["L"]), [Command::Chapter(1)]);
        assert_eq!(run("media", &["S"]), [Command::Screenshot]);
        assert_eq!(run("gallery", &["G"]), [Command::Arrow(Arrow::Bottom)]);
        assert_eq!(run("gallery", &["g", "g"]), [Command::Arrow(Arrow::Top)]);
        assert_eq!(
            run("gallery", &["<Space>"]),
            [Command::Toggle, Command::Arrow(Arrow::By(1))]
        );
        // The same keys as in Satchel's keymap.
        for section in ["scry", "media", "gallery"] {
            assert_eq!(run(section, &["y"]), [Command::Yank]);
            assert_eq!(run(section, &["c", "c"]), [Command::CopyPath]);
            assert_eq!(run(section, &["O"]), [Command::OpenWith]);
        }
        assert_eq!(run("gallery", &["o"]), [Command::Open]);
        // A font: the ScryFont board's keys.
        assert_eq!(run("font", &["h"]), [Command::Arrow(Arrow::By(-1))]);
        assert_eq!(run("font", &["j"]), [Command::Arrow(Arrow::Down)]);
        assert_eq!(run("font", &["+"]), [Command::Zoom(1)]);
        assert_eq!(run("font", &["0"]), [Command::Fit { toggle: false }]);
        assert_eq!(run("font", &["t"]), [Command::Sample]);
        assert_eq!(run("font", &["g"]), [Command::Glyphs]);
        assert_eq!(run("font", &["b"]), [Command::Background(None)]);
        assert_eq!(run("font", &["i"]), [Command::Info]);
        // `g` alone waits for a second `g`, and is the way back to the picture when none comes.
        assert!(matches!(km.step("gallery", &[k("g")]), Outcome::Pending(_)));
        let alone = km.resolve_pending("gallery", &[k("g")]).unwrap();
        assert_eq!(
            Command::parse("gallery", &alone.run[0]).unwrap(),
            Command::Gallery
        );
    }

    #[test]
    fn the_users_file_overrides_and_bad_chords_go_to_the_help() {
        let d = tempfile::tempdir().unwrap();
        let dir = d.path().join("hecate-scry");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join("keymap.toml"),
            r#"[scry]
prepend_keymap = [
    { on = "n", run = "arrow 1", desc = "next" },
    { on = "w", run = "warp", desc = "nothing" },
]
[mgr]
prepend_keymap = [ { on = "Q", run = "whatever", desc = "satchel's" } ]
"#,
        )
        .unwrap();
        let km = load(d.path());
        assert!(matches!(km.step("scry", &[k("n")]), Outcome::Run(_)));
        assert!(matches!(km.step("scry", &[k("w")]), Outcome::None));
        assert!(
            km.help("scry")
                .iter()
                .any(|e| e.keys == "w" && e.state != HelpState::Active)
        );
        // Other apps' sections are left alone.
        assert!(matches!(km.step("mgr", &[k("Q")]), Outcome::Run(_)));
    }
}
