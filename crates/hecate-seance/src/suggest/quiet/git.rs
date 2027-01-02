//! Which of a repository's names a git command takes, and where.

use std::path::PathBuf;

/// What is asked of a repository.
#[derive(Debug, PartialEq, Eq)]
pub struct Question {
    /// Folders to go to first, each from the one before (`-C`).
    pub folders: Vec<PathBuf>,
    pub git_dir: Option<PathBuf>,
    pub wants: Wants,
    /// Where in the typed word the name starts.
    pub at: usize,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Wants {
    pub branches: bool,
    /// Branches on a remote, by the name they have there.
    pub there: There,
    /// The same as `origin/main`.
    pub away: bool,
    pub tags: bool,
    pub remotes: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum There {
    #[default]
    None,
    /// On any, where git makes the branch here when it is asked for.
    New,
    On(String),
}

impl Wants {
    fn branches() -> Wants {
        Wants {
            branches: true,
            ..Wants::default()
        }
    }

    /// Whatever names a commit.
    fn commits() -> Wants {
        Wants {
            away: true,
            tags: true,
            ..Wants::branches()
        }
    }

    fn away() -> Wants {
        Wants {
            away: true,
            ..Wants::default()
        }
    }

    fn tags() -> Wants {
        Wants {
            tags: true,
            ..Wants::default()
        }
    }

    fn remotes() -> Wants {
        Wants {
            remotes: true,
            ..Wants::default()
        }
    }

    fn on(remote: Option<&str>) -> Option<Wants> {
        Some(Wants {
            there: There::On(remote?.to_owned()),
            ..Wants::default()
        })
    }
}

/// `None` where no names belong. `words` are those between `git` and the typed one, `None` for one that
/// only the shell can work out. `word` is the typed one.
pub fn question(words: &[Option<String>], word: &str) -> Option<Question> {
    let mut words = words.iter().map(Option::as_deref);
    let mut folders = vec![];
    let mut git_dir = None;
    let command = loop {
        match words.next()?? {
            "-C" => folders.push(words.next()??.into()),
            "--git-dir" => git_dir = Some(words.next()??.into()),
            "-c" | "--work-tree" | "--namespace" | "--config-env" | "--attr-source" => {
                words.next()?;
            }
            option if option.starts_with('-') => {
                if let Some(dir) = option.strip_prefix("--git-dir=") {
                    git_dir = Some(dir.into());
                }
            }
            command => break command,
        }
    };
    let rest: Vec<Option<&str>> = words.collect();
    let (wants, at) = Line::new(command, &rest)?.wants(word)?;
    Some(Question {
        folders,
        git_dir,
        wants,
        at,
    })
}

/// A command and what was typed behind it.
struct Line<'a> {
    command: &'a str,
    flags: Vec<&'a str>,
    /// What isn't a flag or its value.
    places: Vec<Option<&'a str>>,
    /// The flag that the typed word is the value of.
    value_of: Option<&'a str>,
}

impl<'a> Line<'a> {
    fn new(command: &'a str, rest: &[Option<&'a str>]) -> Option<Line<'a>> {
        let mut line = Line {
            command,
            flags: vec![],
            places: vec![],
            value_of: None,
        };
        for word in rest {
            match word {
                _ if line.value_of.is_some() => line.value_of = None,
                // files come next
                Some("--") => return None,
                Some(flag) if flag.len() > 1 && flag.starts_with('-') => {
                    line.flags.push(flag);
                    line.value_of = takes_value(command, flag).then_some(*flag);
                }
                place => line.places.push(*place),
            }
        }
        Some(line)
    }

    /// Whether one of these flags is there. A letter can be in a bunch of them (`-dr`).
    fn has(&self, letters: &str, names: &[&str]) -> bool {
        self.flags.iter().any(|flag| match flag.strip_prefix("--") {
            Some(name) => names.contains(&name.split_once('=').map_or(name, |(name, _)| name)),
            None => flag.contains(|c| letters.contains(c)),
        })
    }

    /// The names, and where they start in `word`.
    fn wants(&self, word: &str) -> Option<(Wants, usize)> {
        if let Some(flag) = self.value_of {
            return Some((self.value(flag)?, 0));
        }
        if word.starts_with('-') {
            let (flag, _) = word.split_once('=')?;
            return Some((self.value(flag)?, flag.len() + 1));
        }
        let wants = self.place()?;
        let mut at = word.len() - word.trim_start_matches(['^', '+']).len();
        if matches!(self.command, "push" | "fetch" | "pull") {
            if let Some(colon) = word.find(':') {
                at = colon + 1;
            }
        } else if let Some(dots) = word.rfind("..") {
            at = dots + 2;
        }
        // behind a sign stands a branch or a tag, which a remote isn't
        (at == 0 || !wants.remotes).then_some((wants, at))
    }

    fn value(&self, flag: &str) -> Option<Wants> {
        match (self.command, flag) {
            ("branch", "-u" | "--set-upstream-to") => Some(Wants::away()),
            ("rebase", "--onto")
            | ("restore", "-s" | "--source")
            | (
                "branch" | "tag",
                "--contains" | "--no-contains" | "--merged" | "--no-merged" | "--points-at",
            ) => Some(Wants::commits()),
            _ => None,
        }
    }

    fn place(&self) -> Option<Wants> {
        let first = self.places.is_empty();
        let remote = || self.places.first().copied().flatten();
        match self.command {
            "checkout" if self.has("bB", &["orphan"]) => first.then(Wants::commits),
            "checkout" => first.then(|| Wants {
                there: There::New,
                ..Wants::commits()
            }),
            "switch" if self.has("cCd", &["create", "force-create", "detach"]) => first.then(Wants::commits),
            "switch" if self.has("", &["orphan"]) => None,
            "switch" => first.then(|| Wants {
                there: There::New,
                ..Wants::branches()
            }),
            "branch" => {
                if self.has("r", &["remotes"]) && self.has("dD", &["delete"]) {
                    Some(Wants::away())
                } else if self.has(
                    "dDmMcCu",
                    &[
                        "delete",
                        "move",
                        "copy",
                        "set-upstream-to",
                        "unset-upstream",
                        "edit-description",
                    ],
                ) {
                    Some(Wants::branches())
                } else {
                    (self.places.len() == 1).then(Wants::commits)
                }
            }
            "tag" if self.has("dlv", &["delete", "list", "verify"]) => Some(Wants::tags()),
            "tag" => (self.places.len() == 1).then(Wants::commits),
            "verify-tag" => Some(Wants::tags()),
            "push" if first => Some(Wants::remotes()),
            "push" if self.has("d", &["delete"]) => Wants::on(remote()),
            "push" => Some(Wants {
                tags: true,
                ..Wants::branches()
            }),
            "fetch" | "pull" | "ls-remote" if first => Some(Wants::remotes()),
            "fetch" if self.has("", &["multiple"]) => Some(Wants::remotes()),
            "fetch" | "pull" => Wants::on(remote()),
            "remote" => match (remote()?, self.places.len()) {
                ("update", _) => Some(Wants::remotes()),
                (
                    "remove" | "rm" | "rename" | "show" | "prune" | "get-url" | "set-url" | "set-head"
                    | "set-branches",
                    1,
                ) => Some(Wants::remotes()),
                ("set-head" | "set-branches", _) => Wants::on(self.places[1]),
                _ => None,
            },
            "worktree" => (remote()? == "add" && self.places.len() == 2).then(Wants::commits),
            "bisect" => matches!(
                remote()?,
                "start" | "good" | "bad" | "new" | "old" | "skip" | "reset"
            )
            .then(Wants::commits),
            "merge" | "rebase" | "cherry-pick" | "revert" | "reset" | "log" | "shortlog" | "show"
            | "diff" | "difftool" | "describe" | "rev-parse" | "rev-list" | "format-patch" | "range-diff"
            | "merge-base" | "merge-tree" | "name-rev" | "cherry" | "show-branch" | "whatchanged"
            | "archive" | "ls-tree" | "diff-tree" | "diff-index" | "verify-commit" => Some(Wants::commits()),
            _ => None,
        }
    }
}

/// Whether the word behind `flag` is its value.
fn takes_value(command: &str, flag: &str) -> bool {
    let flags: &[&str] = match command {
        "checkout" => &["-b", "-B", "--orphan", "--conflict", "--pathspec-from-file"],
        "switch" => &["-c", "-C", "--create", "--force-create", "--orphan", "--conflict"],
        "branch" => &[
            "-u",
            "--set-upstream-to",
            "--sort",
            "--format",
            "--contains",
            "--no-contains",
            "--merged",
            "--no-merged",
            "--points-at",
        ],
        "tag" => &[
            "-u",
            "--local-user",
            "-m",
            "--message",
            "-F",
            "--file",
            "--cleanup",
            "--sort",
            "--format",
            "--contains",
            "--no-contains",
            "--merged",
            "--no-merged",
            "--points-at",
        ],
        "push" => &["-o", "--push-option", "--receive-pack", "--exec", "--repo"],
        "fetch" | "pull" | "ls-remote" => &[
            "-j",
            "--jobs",
            "-o",
            "--server-option",
            "--depth",
            "--deepen",
            "--shallow-since",
            "--shallow-exclude",
            "--upload-pack",
            "--refmap",
            "--negotiation-tip",
            "-s",
            "--strategy",
            "-X",
            "--strategy-option",
        ],
        "merge" => &[
            "-m",
            "-F",
            "--file",
            "-s",
            "--strategy",
            "-X",
            "--strategy-option",
            "--into-name",
            "--cleanup",
        ],
        "rebase" => &[
            "--onto",
            "-s",
            "--strategy",
            "-X",
            "--strategy-option",
            "-x",
            "--exec",
            "--whitespace",
        ],
        "cherry-pick" | "revert" => &[
            "-m",
            "--mainline",
            "--strategy",
            "-X",
            "--strategy-option",
            "--cleanup",
        ],
        "restore" => &["-s", "--source", "--conflict", "--pathspec-from-file"],
        "worktree" => &["-b", "-B", "--reason"],
        "log" | "show" | "diff" | "shortlog" | "rev-list" | "whatchanged" | "format-patch" => &[
            "-n",
            "-S",
            "-G",
            "-O",
            "-o",
            "--output-directory",
            "--max-count",
            "--skip",
            "--author",
            "--committer",
            "--grep",
            "--since",
            "--after",
            "--until",
            "--before",
        ],
        "archive" => &["-o", "--output", "--format", "--prefix", "--remote", "--exec"],
        "describe" => &["--match", "--exclude", "--candidates"],
        _ => &[],
    };
    flags.contains(&flag)
}
