//! Runs git in checkouts nobody vouched for: one can be an unpacked archive.
//!
//! git obeys a checkout's own `.git/config` and hooks, and both can name programs to run, on a mere
//! `status` too. So every checkout's settings are read first (`git config --list` runs nothing), and then:
//!
//! - `status` runs with the file system monitor, the hooks and every filter switched off. The user's
//!   own filters too: one of them can obey the checkout (git-lfs runs the extensions that its config
//!   names). A file they would have changed is compared as it is.
//! - git looks into submodules with a second git that gets none of that, so it only does when
//!   nothing in their settings names a program. Otherwise each is looked at on its own, like a checkout.
//! - `fetch` has many more settings that run programs, so it only runs when every setting of the
//!   checkout is known to be harmless ([`harmless_for_fetch`]).

use std::ffi::{OsStr, OsString};
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::path::{Path, PathBuf};

use tokio::process::Command;

/// Submodules in submodules, this far down. Any deeper and git isn't let into them.
const DEPTH: u32 = 5;

/// One setting git would use, the last one of a name winning.
#[derive(Debug, Clone, PartialEq)]
pub(super) struct Setting {
    /// Set by the checkout (or by a file its config includes), not by the user or the system.
    own: bool,
    /// The section and the last part in lower case, as git prints them.
    key: Vec<u8>,
    /// `None` for a key without `=`, which means true.
    value: Option<Vec<u8>>,
}

/// Reads `git config --list --show-scope -z`.
pub(super) fn parse_settings(out: &[u8]) -> Vec<Setting> {
    let mut fields = out.split(|&b| b == 0);
    let mut settings = Vec::new();
    while let (Some(scope), Some(entry)) = (fields.next(), fields.next()) {
        let (key, value) = match entry.iter().position(|&b| b == b'\n') {
            Some(i) => (&entry[..i], Some(entry[i + 1..].to_vec())),
            None => (entry, None),
        };
        settings.push(Setting {
            own: !matches!(scope, b"system" | b"global" | b"command"),
            key: key.to_vec(),
            value,
        });
    }
    settings
}

/// `section.sub.name` in its three parts; `sub` can hold dots and anything else.
fn parts(key: &[u8]) -> (&[u8], Option<&[u8]>, &[u8]) {
    let first = key.iter().position(|&b| b == b'.').unwrap_or(key.len());
    let last = key.iter().rposition(|&b| b == b'.').unwrap_or(key.len());
    let name = key.get(last + 1..).unwrap_or_default();
    (&key[..first], key.get(first + 1..last), name)
}

/// What the user's own config has for `key`.
fn of_user<'a>(settings: &'a [Setting], key: &[u8]) -> Option<&'a Setting> {
    settings.iter().rev().find(|s| !s.own && s.key == key)
}

/// Whether the user has the same setting, so that the checkout's changes nothing.
fn same_as_user(settings: &[Setting], s: &Setting) -> bool {
    of_user(settings, &s.key).is_some_and(|u| u.value == s.value)
}

/// Settings that go over the checkout's and the user's, for a git in the checkout itself.
pub(super) fn overrides(settings: &[Setting]) -> Vec<(Vec<u8>, Vec<u8>)> {
    let mut over: Vec<(Vec<u8>, Vec<u8>)> = vec![
        (b"core.fsmonitor".into(), b"false".into()),
        (b"core.hookspath".into(), b"/dev/null".into()),
        (b"protocol.ext.allow".into(), b"never".into()),
    ];
    for s in settings {
        if let (b"filter", Some(_), name) = parts(&s.key) {
            // An empty command is no filter. `required` would then make every file an error.
            let value: &[u8] = if name == b"required" { b"false" } else { b"" };
            over.push((s.key.clone(), value.into()));
        }
    }
    over
}

/// Whether a plain `git status` in a submodule with these settings starts no program but git.
pub(super) fn harmless_for_status(settings: &[Setting]) -> bool {
    settings.iter().all(|s| match parts(&s.key) {
        (b"filter", Some(_), _) => false,
        (b"core", None, b"fsmonitor") => s.value.as_ref().is_none_or(|v| {
            matches!(
                v.to_ascii_lowercase().as_slice(),
                b"" | b"true" | b"false" | b"yes" | b"no" | b"on" | b"off" | b"1" | b"0"
            )
        }),
        _ => true,
    })
}

/// Whether `git fetch` with these settings (and with [`overrides`]) runs nothing the checkout names.
/// A list of what is fine, not of what isn't: git keeps getting new settings that name a program.
pub(super) fn harmless_for_fetch(settings: &[Setting]) -> bool {
    settings
        .iter()
        .filter(|s| s.own)
        .all(|s| fetch_ignores(&s.key) || same_as_user(settings, s))
}

fn fetch_ignores(key: &[u8]) -> bool {
    let (section, sub, name) = parts(key);
    let (Ok(section), Ok(name)) = (std::str::from_utf8(section), std::str::from_utf8(name)) else {
        return false;
    };
    match section {
        // Nothing a fetch, or the housekeeping after it, runs a program for. `filter`, `core.fsmonitor`
        // and `core.hooksPath` are overridden, `core.sshCommand` loses to GIT_SSH_COMMAND.
        "advice" | "alias" | "apply" | "author" | "blame" | "branch" | "checkout" | "clean" | "color"
        | "column" | "commit" | "committer" | "diff" | "difftool" | "extensions" | "filter" | "format"
        | "gitflow" | "github" | "gitlab" | "grep" | "gui" | "help" | "i18n" | "include" | "includeif"
        | "index" | "init" | "interactive" | "lfs" | "log" | "merge" | "mergetool" | "notes" | "pull"
        | "push" | "rebase" | "rerere" | "revert" | "stash" | "status" | "submodule" | "tag" | "url"
        | "user" | "versionsort" | "worktree" => true,
        "core" => matches!(
            name,
            "abbrev"
                | "attributesfile"
                | "autocrlf"
                | "bare"
                | "bigfilethreshold"
                | "checkstat"
                | "commentchar"
                | "commitgraph"
                | "compression"
                | "editor"
                | "eol"
                | "excludesfile"
                | "filemode"
                | "fscache"
                | "fsmonitor"
                | "hookspath"
                | "ignorecase"
                | "logallrefupdates"
                | "longpaths"
                | "loosecompression"
                | "multipackindex"
                | "pager"
                | "precomposeunicode"
                | "preloadindex"
                | "protecthfs"
                | "protectntfs"
                | "quotepath"
                | "repositoryformatversion"
                | "safecrlf"
                | "sharedrepository"
                | "sparsecheckout"
                | "sparsecheckoutcone"
                | "splitindex"
                | "sshcommand"
                | "symlinks"
                | "trustctime"
                | "untrackedcache"
                | "whitespace"
                | "worktree"
        ),
        "remote" => matches!(
            name,
            "fetch"
                | "followremotehead"
                | "gh-resolved"
                | "mirror"
                | "partialclonefilter"
                | "promisor"
                | "proxy"
                | "prune"
                | "prunetags"
                | "push"
                | "pushdefault"
                | "pushurl"
                | "skipdefaultupdate"
                | "skipfetchall"
                | "tagopt"
                | "url"
        ),
        "credential" => matches!(name, "username" | "usehttppath"),
        "fetch" => matches!(
            name,
            "all"
                | "fsckobjects"
                | "output"
                | "parallel"
                | "prune"
                | "prunetags"
                | "recursesubmodules"
                | "showforcedupdates"
                | "unpacklimit"
                | "writecommitgraph"
        ),
        "gc" => matches!(
            name,
            "auto"
                | "autodetach"
                | "autopacklimit"
                | "pruneexpire"
                | "reflogexpire"
                | "reflogexpireunreachable"
                | "writecommitgraph"
        ),
        "http" => matches!(
            name,
            "lowspeedlimit" | "lowspeedtime" | "postbuffer" | "proxy" | "version"
        ),
        "maintenance" => matches!(name, "auto" | "strategy"),
        "pack" => matches!(
            name,
            "compression"
                | "deltacachesize"
                | "depth"
                | "packsizelimit"
                | "threads"
                | "window"
                | "windowmemory"
        ),
        "protocol" => sub.is_none() && name == "version",
        "transfer" => matches!(name, "fsckobjects" | "unpacklimit"),
        _ => false,
    }
}

/// The settings a checkout is looked at with, and git commands that keep to them.
pub(super) struct Checkout {
    dir: PathBuf,
    env: Vec<(&'static str, OsString)>,
    settings: Vec<Setting>,
}

impl Checkout {
    /// Reads the settings of the checkout `dir`; `env` is added to every git. `None` when git can't
    /// read them.
    pub(super) async fn open(dir: &Path, env: &[(&'static str, OsString)]) -> Option<Checkout> {
        // With a broken `.git` in `dir`, git would take the repository of a folder above it.
        let mut env = env.to_vec();
        let real = dir.canonicalize().ok()?;
        env.push(("GIT_CEILING_DIRECTORIES", real.parent()?.into()));
        let settings = settings(Command::new("git").arg("-C").arg(dir), &env).await?;
        Some(Checkout {
            dir: dir.to_owned(),
            env,
            settings,
        })
    }

    /// Adds what every git in this checkout gets.
    fn protect(&self, git: &mut Command) {
        git.envs(self.env.iter().map(|(k, v)| (k, v)));
        git.env("LANG", "C").env("LC_ALL", "C");
        // Behind the ones the user's environment may have.
        let count = self
            .env
            .iter()
            .find(|(k, _)| *k == "GIT_CONFIG_COUNT")
            .map(|(_, v)| v.clone())
            .or_else(|| std::env::var_os("GIT_CONFIG_COUNT"))
            .and_then(|v| v.to_str()?.parse::<usize>().ok())
            .unwrap_or(0);
        let over = overrides(&self.settings);
        git.env("GIT_CONFIG_COUNT", (count + over.len()).to_string());
        for (i, (key, value)) in over.into_iter().enumerate() {
            let i = count + i;
            git.env(format!("GIT_CONFIG_KEY_{i}"), OsString::from_vec(key));
            git.env(format!("GIT_CONFIG_VALUE_{i}"), OsString::from_vec(value));
        }
        // A checkout is the folder it is in, wherever its config points.
        if self.settings.iter().any(|s| s.own && s.key == b"core.worktree") {
            git.env("GIT_WORK_TREE", &self.dir);
        }
    }

    /// `git status --porcelain=v2 --branch`. Writes nothing and never goes to a remote.
    pub(super) async fn status(&self) -> Option<Vec<u8>> {
        self.status_down(DEPTH).await
    }

    async fn status_down(&self, depth: u32) -> Option<Vec<u8>> {
        let mut list = Command::new("git");
        list.arg("-C").arg(&self.dir);
        self.protect(&mut list);
        let submodules = submodules(list).await?;
        let into_submodules = harmless_submodules(&submodules, &self.dir, &self.env, depth).await;

        let mut git = Command::new("git");
        git.arg("-C")
            .arg(&self.dir)
            .args(["--no-optional-locks", "-c", "core.quotePath=false"])
            .args(["status", "--porcelain=v2", "--branch"]);
        if !into_submodules {
            git.arg("--ignore-submodules=dirty");
        }
        self.protect(&mut git);
        offline(&mut git);
        let out = git.output().await.ok()?;
        if !out.status.success() {
            return None;
        }
        let mut status = out.stdout;
        if !into_submodules && depth > 0 {
            for sub in &submodules {
                let end = [b" ".as_slice(), sub].concat();
                if status.split(|&b| b == b'\n').any(|line| line.ends_with(&end)) {
                    continue;
                }
                let dir = self.dir.join(OsStr::from_bytes(sub));
                if dir.join(".git").symlink_metadata().is_err() {
                    continue;
                }
                let Some(inside) = Checkout::open(&dir, &self.env).await else {
                    continue;
                };
                let inside = Box::pin(inside.status_down(depth - 1)).await.unwrap_or_default();
                if inside
                    .split(|&b| b == b'\n')
                    .any(|line| !line.is_empty() && !line.starts_with(b"#"))
                {
                    status.extend_from_slice(&[b"1 .M S.M.".as_slice(), &end, b"\n"].concat());
                }
            }
        }
        Some(status)
    }

    /// Fetches the checkout's remote, never prompting, when nothing in its settings stops it.
    pub(super) async fn fetch(&self) {
        if !harmless_for_fetch(&self.settings) {
            return;
        }
        let mut git = Command::new("timeout");
        git.args(["30", "git", "-C"]).arg(&self.dir).args([
            "fetch",
            "--quiet",
            "--no-tags",
            "--no-recurse-submodules",
        ]);
        self.protect(&mut git);
        let _ = git
            .env("GIT_TERMINAL_PROMPT", "0")
            .env("GIT_SSH_COMMAND", "ssh -o BatchMode=yes -o ConnectTimeout=10")
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status()
            .await;
    }
}

/// Keeps git, and the gits it starts, from fetching the missing objects of a partial clone: that
/// runs what the remote's settings name.
fn offline(git: &mut Command) {
    git.env("GIT_NO_LAZY_FETCH", "1")
        .env("GIT_ALLOW_PROTOCOL", "none")
        .env("GIT_OPTIONAL_LOCKS", "0");
}

async fn settings(git: &mut Command, env: &[(&'static str, OsString)]) -> Option<Vec<Setting>> {
    let out = git
        .args(["config", "--list", "--show-scope", "--includes", "-z"])
        .envs(env.iter().map(|(k, v)| (k, v)))
        .output()
        .await
        .ok()?;
    out.status.success().then(|| parse_settings(&out.stdout))
}

/// The submodules in the index, by path. `git` is a git for the work tree, without a command yet.
async fn submodules(mut git: Command) -> Option<Vec<Vec<u8>>> {
    git.args(["ls-files", "--stage", "-z"]);
    offline(&mut git);
    let out = git.output().await.ok()?;
    if !out.status.success() {
        return None;
    }
    let mut paths: Vec<Vec<u8>> = out
        .stdout
        .split(|&b| b == 0)
        .filter(|entry| entry.starts_with(b"160000 "))
        .filter_map(|entry| Some(entry[entry.iter().position(|&b| b == b'\t')? + 1..].to_vec()))
        .collect();
    // A conflict lists one more than once.
    paths.dedup();
    Some(paths)
}

/// Whether git may look into all of `submodules` of the work tree `top`, and into theirs.
async fn harmless_submodules(
    submodules: &[Vec<u8>],
    top: &Path,
    env: &[(&'static str, OsString)],
    depth: u32,
) -> bool {
    for sub in submodules {
        let sub = top.join(OsStr::from_bytes(sub));
        if sub.join(".git").symlink_metadata().is_err() {
            continue;
        }
        if depth == 0 || !harmless_submodule(&sub, env, depth - 1).await {
            return false;
        }
    }
    true
}

async fn harmless_submodule(sub: &Path, env: &[(&'static str, OsString)], depth: u32) -> bool {
    // The same way git goes into a submodule.
    let git = || {
        let mut git = Command::new("git");
        git.arg("-C").arg(sub).arg("--git-dir=.git");
        git.envs(env.iter().map(|(k, v)| (k, v)));
        git
    };
    let Some(settings) = settings(&mut git(), env).await else {
        return false;
    };
    if !harmless_for_status(&settings) {
        return false;
    }
    // git follows `core.worktree` there, and the submodules in it would be other ones than these.
    let Ok(out) = git().args(["rev-parse", "--show-toplevel"]).output().await else {
        return false;
    };
    let top = out.stdout.strip_suffix(b"\n").unwrap_or(&out.stdout);
    let same = match (
        Path::new(OsStr::from_bytes(top)).canonicalize(),
        sub.canonicalize(),
    ) {
        (Ok(a), Ok(b)) => a == b,
        _ => false,
    };
    if !same {
        return false;
    }
    match submodules(git()).await {
        Some(theirs) => Box::pin(harmless_submodules(&theirs, sub, env, depth)).await,
        None => false,
    }
}
