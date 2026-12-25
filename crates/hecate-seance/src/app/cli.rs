//! What a window is opened with: the command line, the way kitty, foot and xterm have it, so that
//! whatever starts one of those can start this one.

use std::ffi::{OsStr, OsString};
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::path::{Path, PathBuf};

pub const APP_ID: &str = "hecate-seance";

pub const USAGE: &str = "usage: hecate-seance [OPTION...] [COMMAND [ARGUMENT...]]

Opens a terminal with your shell in it, or with COMMAND: then the window closes when the command
ends well, and stays when it fails.

  -e COMMAND...              the command, for programs that start a terminal with -e
      --hold                 stay when the command ended well, too
      --title TITLE          the window's title, instead of what runs in it
      --class ID             the window's app id, for window rules (also --app-id)
      --working-directory FOLDER
                             where it starts (also -d)
      --alone                in a process of its own
  -h, --help                 this text
  -V, --version              the version

It returns with the command's status once the command is done and its tab closed.
ctrl shift / shows every key.
Settings: ~/.config/hecate-seance/config.toml, keys: ~/.config/hecate-seance/keymap.toml.";

/// A window to open.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Open {
    /// Nothing for the shell.
    pub command: Vec<OsString>,
    pub hold: bool,
    pub title: Option<String>,
    pub class: Option<String>,
    pub folder: PathBuf,
    pub alone: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Ask {
    Open(Open),
    Help,
    Version,
}

/// Reads the arguments, without the program's own name. `cwd` is where the caller is.
pub fn parse(args: &[OsString], cwd: &Path) -> Result<Ask, String> {
    let mut open = Open {
        folder: cwd.to_owned(),
        ..Open::default()
    };
    let mut args = args.iter();
    while let Some(arg) = args.next() {
        let bytes = arg.as_bytes();
        // `--name=value`
        let (name, joined) = match bytes.iter().position(|b| *b == b'=') {
            Some(at) if bytes.starts_with(b"--") => (&bytes[..at], Some(&bytes[at + 1..])),
            _ => (bytes, None),
        };
        let mut value = || -> Result<OsString, String> {
            joined
                .map(|v| OsStr::from_bytes(v).to_owned())
                .or_else(|| args.next().cloned())
                .ok_or_else(|| format!("{} needs a value", String::from_utf8_lossy(name)))
        };
        match name {
            b"--title" | b"-T" => open.title = Some(words(value()?)),
            b"--class" | b"--app-id" => open.class = Some(words(value()?)).filter(|c| !c.is_empty()),
            b"--working-directory" | b"--directory" | b"-d" => open.folder = cwd.join(value()?),
            _ if joined.is_some() => return Err(unknown(arg)),
            b"--hold" => open.hold = true,
            b"--alone" => open.alone = true,
            b"-h" | b"--help" => return Ok(Ask::Help),
            b"-V" | b"--version" => return Ok(Ask::Version),
            // the rest is the command's, whatever it looks like
            b"-e" | b"--" => {
                open.command = args.cloned().collect();
                break;
            }
            [b'-', _, ..] => return Err(unknown(arg)),
            _ => {
                open.command = std::iter::once(arg).chain(args).cloned().collect();
                break;
            }
        }
    }
    if open.command.first().is_some_and(|c| c.is_empty()) {
        return Err("the command has no name".into());
    }
    Ok(Ask::Open(open))
}

fn unknown(arg: &OsStr) -> String {
    format!("unknown option {}", arg.to_string_lossy())
}

fn words(value: OsString) -> String {
    String::from_utf8_lossy(&value.into_vec()).into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn of(args: &[&str]) -> Result<Ask, String> {
        let args: Vec<OsString> = args.iter().map(OsString::from).collect();
        parse(&args, Path::new("/home/cakes"))
    }

    fn open(args: &[&str]) -> Open {
        match of(args) {
            Ok(Ask::Open(open)) => open,
            other => panic!("{args:?}: {other:?}"),
        }
    }

    #[test]
    fn a_command_keeps_its_own_options() {
        let same = [
            &["btop", "--hold", "-h"][..],
            &["-e", "btop", "--hold", "-h"],
            &["--", "btop", "--hold", "-h"],
        ];
        for args in same {
            let open = open(args);
            assert_eq!(open.command, ["btop", "--hold", "-h"], "{args:?}");
            assert!(!open.hold);
        }
        assert!(open(&[]).command.is_empty());
        assert!(open(&["-e"]).command.is_empty());
    }

    #[test]
    fn options_come_with_a_value_or_joined_to_it() {
        for args in [
            &[
                "--class", "notes", "--title", "my notes", "--hold", "-d", "docs", "nvim",
            ][..],
            &[
                "--app-id=notes",
                "--title=my notes",
                "--hold",
                "--working-directory=docs",
                "nvim",
            ],
        ] {
            let expected = Open {
                command: vec!["nvim".into()],
                hold: true,
                title: Some("my notes".into()),
                class: Some("notes".into()),
                folder: "/home/cakes/docs".into(),
                alone: false,
            };
            assert_eq!(open(args), expected, "{args:?}");
        }
        assert_eq!(open(&["--title=a=b"]).title.as_deref(), Some("a=b"));
    }

    #[test]
    fn mistakes_are_said() {
        assert_eq!(of(&["--title"]), Err("--title needs a value".into()));
        assert_eq!(of(&["--titel", "x"]), Err("unknown option --titel".into()));
        assert_eq!(of(&["--hold=yes"]), Err("unknown option --hold=yes".into()));
        assert!(of(&["-e", ""]).is_err());
        assert_eq!(of(&["--help"]), Ok(Ask::Help));
    }
}
