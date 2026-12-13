//! The `:` line: what each command means, parsed once into a [`Cmd`].
//!
//! Vim's names where Scribe has the thing: `w`, `w!` (save as root, the "save as root" bar's
//! `:w!`), `w <path>` (a copy), `wq`/`x`, `wa`, `q`, `q!`, `qa`, `qa!`, `e <file>`, `e!`
//! (reload), `tabnew`/`tabe [file]`, `tabn`, `tabp`, `tabc`, a line number, `set`, `syntax`,
//! `%s/find/replace/[g][i]`, `noh`.

/// One `:` command.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Cmd {
    /// `w [path]`: save, or save a copy at `path`. `root`: `w!`, through the helper.
    Write {
        path: Option<String>,
        root: bool,
    },
    /// `wq`, `x`: save, then close the tab.
    WriteQuit,
    /// `wa`: save every changed tab.
    WriteAll,
    /// `q`, `tabc`: close the tab (asks when it has changes, unless `force`).
    Close {
        force: bool,
    },
    /// `qa`: quit (asks about changed tabs, unless `force`).
    QuitAll {
        force: bool,
    },
    /// `wqa`, `xa`: save every changed tab and quit.
    WriteQuitAll,
    /// `e <file>`: open a file in a new tab (or go to its tab). `e!`: read this one again.
    Edit {
        path: Option<String>,
        force: bool,
    },
    /// `tabnew [file]`, `tabe [file]`: a new tab, empty or with a file.
    TabNew(Option<String>),
    TabNext,
    TabPrev,
    /// `26`: go to line 26 (1-based).
    Goto(usize),
    Set(Vec<SetOpt>),
    /// `syntax toml`: highlight as another language.
    Syntax(String),
    /// `%s/pattern/replacement/flags`: replace every match (`g` is implied, `i` ignores case,
    /// `l` is literal).
    Substitute {
        pattern: String,
        replacement: String,
        case: bool,
        regex: bool,
    },
    /// `noh`: stop lighting the matches.
    NoHighlight,
    /// `draft`: a copy of this tab's text as a new draft.
    Draft,
    Help,
}

/// One `set` option.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SetOpt {
    Wrap(bool),
    Numbers(bool),
    /// `ro` / `noro`: the tab's own read-only switch.
    ReadOnly(bool),
    Modal(bool),
    /// `whitespace=none|trailing|all`, `list` (all) / `nolist` (trailing).
    Whitespace(String),
    Scrolloff(usize),
}

fn arg(rest: &str) -> Option<String> {
    let r = rest.trim();
    (!r.is_empty()).then(|| r.to_string())
}

fn set_opt(word: &str) -> Result<SetOpt, String> {
    if let Some((k, v)) = word.split_once('=') {
        return match k {
            "whitespace" | "ws" => match v {
                "none" | "trailing" | "all" => Ok(SetOpt::Whitespace(v.into())),
                _ => Err(format!("whitespace is none, trailing or all, not {v}")),
            },
            "scrolloff" | "so" => v
                .parse()
                .ok()
                .filter(|n| *n <= 100)
                .map(SetOpt::Scrolloff)
                .ok_or_else(|| format!("scrolloff is a number up to 100, not {v}")),
            _ => Err(format!("no setting {k}")),
        };
    }
    Ok(match word {
        "wrap" => SetOpt::Wrap(true),
        "nowrap" => SetOpt::Wrap(false),
        "number" | "nu" => SetOpt::Numbers(true),
        "nonumber" | "nonu" => SetOpt::Numbers(false),
        "ro" | "readonly" => SetOpt::ReadOnly(true),
        "noro" | "noreadonly" => SetOpt::ReadOnly(false),
        "modal" => SetOpt::Modal(true),
        "nomodal" => SetOpt::Modal(false),
        "list" => SetOpt::Whitespace("all".into()),
        "nolist" => SetOpt::Whitespace("trailing".into()),
        _ => return Err(format!("no setting {word}")),
    })
}

/// Splits `s/a/b/flags` on its delimiter (the first character), honouring `\` escapes of the
/// delimiter.
fn substitute(body: &str) -> Result<Cmd, String> {
    let mut chars = body.chars();
    let Some(delim) = chars.next() else {
        return Err("s needs /find/replace/".into());
    };
    if delim.is_alphanumeric() || delim == '\\' || delim.is_whitespace() {
        return Err("s needs /find/replace/".into());
    }
    let mut parts = vec![String::new()];
    let mut escaped = false;
    for c in chars {
        if escaped {
            if c != delim {
                parts.last_mut().unwrap().push('\\');
            }
            parts.last_mut().unwrap().push(c);
            escaped = false;
        } else if c == '\\' {
            escaped = true;
        } else if c == delim && parts.len() < 3 {
            parts.push(String::new());
        } else {
            parts.last_mut().unwrap().push(c);
        }
    }
    if escaped {
        parts.last_mut().unwrap().push('\\');
    }
    if parts[0].is_empty() {
        return Err("s needs /find/replace/".into());
    }
    let flags = parts.get(2).cloned().unwrap_or_default();
    if let Some(bad) = flags.chars().find(|c| !"gil".contains(*c)) {
        return Err(format!("s: no flag {bad} (g, i and l are)"));
    }
    Ok(Cmd::Substitute {
        pattern: parts[0].clone(),
        replacement: parts.get(1).cloned().unwrap_or_default(),
        case: !flags.contains('i'),
        regex: !flags.contains('l'),
    })
}

/// Parses a `:` line (without the colon).
pub fn parse(line: &str) -> Result<Cmd, String> {
    let line = line.trim();
    if line.is_empty() {
        return Err(String::new());
    }
    if let Ok(n) = line.parse::<usize>() {
        return Ok(Cmd::Goto(n.max(1)));
    }
    if let Some(body) = line.strip_prefix("%s") {
        return substitute(body);
    }
    if line.starts_with('s') && line[1..].starts_with(|c: char| !c.is_alphanumeric() && !c.is_whitespace()) {
        return Err("only %s (every line) replaces: use the find prompt (/) for one match".into());
    }
    let split = line.find(|c: char| c.is_whitespace()).unwrap_or(line.len());
    let (word, rest) = line.split_at(split);
    let (word, bang) = match word.strip_suffix('!') {
        Some(w) => (w, true),
        None => (word, false),
    };
    let no_arg = |cmd: Cmd| {
        if rest.trim().is_empty() {
            Ok(cmd)
        } else {
            Err(format!("{word} takes nothing after it"))
        }
    };
    match word {
        "w" | "write" => Ok(Cmd::Write {
            path: arg(rest),
            root: bang,
        }),
        "wq" | "x" | "xit" => no_arg(Cmd::WriteQuit),
        "wa" | "wall" => no_arg(Cmd::WriteAll),
        "wqa" | "wqall" | "xa" | "xall" => no_arg(Cmd::WriteQuitAll),
        "q" | "quit" | "tabc" | "tabclose" | "clo" | "close" => no_arg(Cmd::Close { force: bang }),
        "qa" | "qall" | "quitall" => no_arg(Cmd::QuitAll { force: bang }),
        "e" | "edit" => Ok(Cmd::Edit {
            path: arg(rest),
            force: bang,
        }),
        "tabnew" | "tabe" | "tabedit" => Ok(Cmd::TabNew(arg(rest))),
        "tabn" | "tabnext" | "bn" => no_arg(Cmd::TabNext),
        "tabp" | "tabprevious" | "tabN" | "bp" => no_arg(Cmd::TabPrev),
        "set" | "se" => {
            let opts: Result<Vec<_>, _> = rest.split_whitespace().map(set_opt).collect();
            let opts = opts?;
            if opts.is_empty() {
                return Err("set what? wrap, number, ro, modal, list, whitespace=, scrolloff=".into());
            }
            Ok(Cmd::Set(opts))
        }
        "syntax" | "syn" | "setf" | "ft" => arg(rest)
            .map(Cmd::Syntax)
            .ok_or_else(|| "syntax needs a name: toml, nix, json, ...".into()),
        "noh" | "nohlsearch" => no_arg(Cmd::NoHighlight),
        "draft" => no_arg(Cmd::Draft),
        "h" | "help" => no_arg(Cmd::Help),
        _ => Err(format!("not a command: {word}")),
    }
}

/// The commands the `:` line completes, with what they do.
pub const LIST: &[(&str, &str)] = &[
    ("w", "save (w! as root, w <path> a copy)"),
    ("wq", "save and close the tab"),
    ("wa", "save every changed tab"),
    ("q", "close the tab (q! without saving)"),
    ("qa", "quit (qa! without saving)"),
    ("e", "open a file (e! reads this one again)"),
    ("tabnew", "a new tab"),
    ("set", "wrap, number, ro, modal, list, whitespace=, scrolloff="),
    ("syntax", "highlight as another language"),
    ("%s", "%s/find/replace/ every match"),
    ("noh", "stop lighting matches"),
    ("draft", "copy this text to a draft tab"),
];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn writes_and_quits() {
        assert_eq!(
            parse("w").unwrap(),
            Cmd::Write {
                path: None,
                root: false
            }
        );
        assert_eq!(
            parse("w!").unwrap(),
            Cmd::Write {
                path: None,
                root: true
            }
        );
        assert_eq!(
            parse("w ~/copy.nix").unwrap(),
            Cmd::Write {
                path: Some("~/copy.nix".into()),
                root: false
            }
        );
        assert_eq!(parse("wq").unwrap(), Cmd::WriteQuit);
        assert_eq!(parse("x").unwrap(), Cmd::WriteQuit);
        assert_eq!(parse("q").unwrap(), Cmd::Close { force: false });
        assert_eq!(parse("q!").unwrap(), Cmd::Close { force: true });
        assert_eq!(parse("qa!").unwrap(), Cmd::QuitAll { force: true });
        assert_eq!(parse("wqa").unwrap(), Cmd::WriteQuitAll);
        assert!(parse("q now").is_err());
    }

    #[test]
    fn numbers_tabs_and_edit() {
        assert_eq!(parse("26").unwrap(), Cmd::Goto(26));
        assert_eq!(parse("0").unwrap(), Cmd::Goto(1));
        assert_eq!(
            parse("e /etc/hosts").unwrap(),
            Cmd::Edit {
                path: Some("/etc/hosts".into()),
                force: false
            }
        );
        assert_eq!(
            parse("e!").unwrap(),
            Cmd::Edit {
                path: None,
                force: true
            }
        );
        assert_eq!(parse("tabnew").unwrap(), Cmd::TabNew(None));
        assert_eq!(
            parse("tabe a b.txt").unwrap(),
            Cmd::TabNew(Some("a b.txt".into()))
        );
        assert_eq!(parse("tabn").unwrap(), Cmd::TabNext);
    }

    #[test]
    fn set_and_syntax() {
        assert_eq!(
            parse("set wrap nonu whitespace=all").unwrap(),
            Cmd::Set(vec![
                SetOpt::Wrap(true),
                SetOpt::Numbers(false),
                SetOpt::Whitespace("all".into())
            ])
        );
        assert!(parse("set colour=red").is_err());
        assert!(parse("set").is_err());
        assert_eq!(parse("syntax nix").unwrap(), Cmd::Syntax("nix".into()));
        assert!(parse("frobnicate").is_err());
    }

    #[test]
    fn substitute_splits_on_its_delimiter() {
        assert_eq!(
            parse(r"%s/moe\.haiiro\.(\w+)/hecate-$1/g").unwrap(),
            Cmd::Substitute {
                pattern: r"moe\.haiiro\.(\w+)".into(),
                replacement: "hecate-$1".into(),
                case: true,
                regex: true
            }
        );
        assert_eq!(
            parse(r"%s#a\#b#c#il").unwrap(),
            Cmd::Substitute {
                pattern: "a#b".into(),
                replacement: "c".into(),
                case: false,
                regex: false
            }
        );
        assert!(parse("%s/a").is_ok(), "an empty replacement deletes");
        assert!(parse("%s//b/").is_err());
        assert!(parse("%s/a/b/z").is_err());
        assert!(parse("s/a/b/").is_err(), "single-line s is not offered");
        assert!(parse("set wrap").is_ok(), "set is not s");
    }
}
