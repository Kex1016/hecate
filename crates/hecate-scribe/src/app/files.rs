//! Opening, saving (as the user and as root), the checks on save, closing and quitting.

use std::path::{Path, PathBuf};
use std::time::Instant;

use haiiro_iced::iced::{self, Task};

use crate::helper;
use crate::widget::{Mark, MarkKind, Query};

use super::check;
use super::origin;
use super::prompt::{ARM, After, Prompt};
use super::save::{self, OnDisk, SaveError};
use super::tab::{Access, Refusal, Tab};
use super::{App, Message};

/// Runs `work` on a thread of its own and hands its result to `done` on the UI thread.
pub fn background<T: Send + 'static>(
    work: impl FnOnce() -> T + Send + 'static,
    done: impl FnOnce(T) -> Message + Send + 'static,
) -> Task<Message> {
    let (tx, rx) = futures::channel::oneshot::channel();
    std::thread::Builder::new()
        .name("scribe-work".into())
        .spawn(move || {
            let _ = tx.send(work());
        })
        .expect("spawn a worker");
    Task::perform(async move { rx.await.ok() }, move |r| match r {
        Some(v) => done(v),
        None => Message::Nothing,
    })
}

/// `~/x`, `./x` and plain relative names against `cwd`, then `.` and `..` folded.
pub fn expand(arg: &str, cwd: &Path, home: &Path) -> PathBuf {
    let p = if arg == "~" {
        home.to_path_buf()
    } else if let Some(rest) = arg.strip_prefix("~/") {
        home.join(rest)
    } else {
        cwd.join(arg)
    };
    let mut out = PathBuf::new();
    for c in p.components() {
        match c {
            std::path::Component::ParentDir => {
                out.pop();
            }
            std::path::Component::CurDir => {}
            other => out.push(other.as_os_str()),
        }
    }
    out
}

/// `file:12` or `file:12:5`, when `file` alone isn't a file that exists.
pub fn split_line(arg: &str) -> (String, Option<(usize, usize)>) {
    if Path::new(arg).exists() {
        return (arg.to_string(), None);
    }
    let mut parts = arg.rsplitn(3, ':');
    let last = parts.next();
    let mid = parts.next();
    let head = parts.next();
    let num = |s: Option<&str>| s.and_then(|s| s.parse::<usize>().ok());
    match (head, num(mid), num(last)) {
        (Some(h), Some(l), Some(c)) if !h.is_empty() => (h.to_string(), Some((l, c))),
        _ => match (mid, num(last)) {
            (Some(m), Some(l)) if !m.is_empty() => {
                let file = match head {
                    Some(h) => format!("{h}:{m}"),
                    None => m.to_string(),
                };
                (file, Some((l, 1)))
            }
            _ => (arg.to_string(), None),
        },
    }
}

impl App {
    /// Opens a file in a new tab (or goes to the tab that has it) and moves to `at` (1-based).
    pub fn open(&mut self, path: &Path, at: Option<(usize, usize)>) {
        if let Some(i) = self.tabs.iter().position(|t| t.path.as_deref() == Some(path)) {
            self.active = i;
        } else {
            let id = self.id();
            match Tab::open(id, path, &self.keys, &self.home, &self.config) {
                Ok(t) => {
                    let note = t.editor.document().read_only().map(|r| r.to_string());
                    self.tabs.push(t);
                    self.active = self.tabs.len() - 1;
                    if !path.exists() {
                        self.say(
                            format!("{}: a new file, made when you save", self.tab().shown(&self.home)),
                            false,
                        );
                    } else if let Some(n) = note
                        && self.tab().store.is_none()
                    {
                        self.say(n, false);
                    }
                }
                Err(Refusal::Binary { size, hex }) => {
                    self.tabs.push(Tab::binary(id, path, size, &hex, &self.keys));
                    self.active = self.tabs.len() - 1;
                    self.say(format!("{}: a binary file, shown as hex", path.display()), true);
                }
                Err(Refusal::Other(m)) => {
                    self.say(m, true);
                    return;
                }
            }
        }
        if let Some((line, col)) = at {
            self.tab_mut()
                .editor
                .goto(line.saturating_sub(1), col.saturating_sub(1));
        }
    }

    pub fn new_draft(&mut self, text: String, name: String, syntax: Option<String>) {
        let id = self.id();
        let t = Tab::draft(id, &text, name, syntax.as_deref(), &self.keys);
        let at = (self.active + 1).min(self.tabs.len());
        self.tabs.insert(at, t);
        self.active = at;
    }

    /// `:w [path]`, Ctrl+S. `root`: through the helper.
    pub fn write(&mut self, i: usize, to: Option<&str>, root: bool) -> Task<Message> {
        let tab = &self.tabs[i];
        if let Some(r) = tab.editor.document().read_only()
            && !(tab.held && to.is_none())
            && to.is_none()
        {
            let hint = if tab.store.is_some() {
                "copy it to a draft (g d) to change it"
            } else {
                "save a copy with :w <path>"
            };
            self.say(format!("{r}: {hint}"), true);
            return Task::none();
        }
        let target = match (to, &tab.path) {
            (Some(arg), _) => {
                let mut p = expand(arg, &self.cwd, &self.home);
                if arg.ends_with('/') || p.is_dir() {
                    p = p.join(tab.label());
                }
                Some(p)
            }
            (None, Some(p)) => Some(p.clone()),
            (None, None) => None,
        };
        let Some(target) = target else {
            self.prompt = Some(Prompt::command("w "));
            self.say("a draft needs a name: :w <path>", false);
            return Task::none();
        };
        let bytes = match tab.editor.document().to_bytes() {
            Ok(b) => b,
            Err(r) => {
                self.say(r.to_string(), true);
                return Task::none();
            }
        };
        let same = tab.path.as_deref() == Some(target.as_path());
        if root {
            return self.write_root(i, target, bytes, same);
        }
        if !same && tab.path.is_some() {
            // A copy: never over a file that is there.
            if std::fs::symlink_metadata(&target).is_ok() {
                self.say(format!("{} exists: pick another name", target.display()), true);
                return Task::none();
            }
            return match save::save(&target, &bytes, None, false) {
                Ok(_) => {
                    self.say(
                        format!("saved a copy as {}", super::tab::tilde(&target, &self.home)),
                        false,
                    );
                    Task::none()
                }
                Err(e) => {
                    self.say(e.to_string(), true);
                    Task::none()
                }
            };
        }
        let was = if same { tab.disk } else { OnDisk::read(&target) };
        let draft_to_new = tab.path.is_none();
        if draft_to_new && std::fs::symlink_metadata(&target).is_ok() {
            self.say(format!("{} exists: pick another name", target.display()), true);
            return Task::none();
        }
        match save::save(&target, &bytes, if draft_to_new { None } else { was }, false) {
            Ok(disk) => self.saved(i, target, disk),
            Err(SaveError::Changed) => {
                self.prompt = Some(Prompt::Changed {
                    tab: i,
                    root: false,
                    armed: Instant::now() + ARM,
                });
                Task::none()
            }
            Err(SaveError::NeedsRoot(m)) => {
                if self.tabs[i].path.is_none() {
                    self.tabs[i].path = Some(target);
                    self.tabs[i].draft = None;
                }
                let t = &mut self.tabs[i];
                t.access = Access::RootOnly {
                    owner: "root".into(),
                    mode: t.disk.map(|d| d.mode),
                };
                self.say(format!("{m}: :w! saves as root"), true);
                Task::none()
            }
            Err(SaveError::Failed(m)) => {
                self.say(m, true);
                Task::none()
            }
        }
    }

    /// Saves over a file that changed on disk (the question's `y`).
    pub fn overwrite(&mut self, i: usize, root: bool) -> Task<Message> {
        let tab = &self.tabs[i];
        let Some(path) = tab.path.clone() else {
            return Task::none();
        };
        let Ok(bytes) = tab.editor.document().to_bytes() else {
            return Task::none();
        };
        if root {
            // The helper insists on the file it is told about: tell it about the one there now.
            self.tabs[i].disk = OnDisk::read(&path);
            return self.write_root(i, path, bytes, true);
        }
        match save::save(&path, &bytes, None, true) {
            Ok(disk) => self.saved(i, path, disk),
            Err(e) => {
                self.say(e.to_string(), true);
                Task::none()
            }
        }
    }

    /// Reads the file again, dropping the changes (`:e!`, the question's `r`).
    pub fn reload(&mut self, i: usize) {
        let Some(path) = self.tabs[i].path.clone() else {
            return;
        };
        let id = self.tabs[i].id;
        let (line, _) = self.tabs[i].editor.position();
        match Tab::open(id, &path, &self.keys, &self.home, &self.config) {
            Ok(mut t) => {
                t.editor.goto(line, 0);
                self.tabs[i] = t;
                self.say("read again from disk", false);
            }
            Err(_) => self.say(format!("{}: can't be read again", path.display()), true),
        }
    }

    fn saved(&mut self, i: usize, path: PathBuf, disk: OnDisk) -> Task<Message> {
        let t = &mut self.tabs[i];
        t.path = Some(path);
        t.draft = None;
        t.disk = Some(disk);
        t.editor.mark_saved();
        t.refresh_facts(&self.home, &self.config);
        let name = t.label();
        self.say(format!("saved {name}"), false);
        let check = self.check(i);
        let after = self.after_saves();
        Task::batch([check, after])
    }

    /// The save as root: the real path (through links), the text in a memfd, the helper.
    fn write_root(&mut self, i: usize, target: PathBuf, bytes: Vec<u8>, same: bool) -> Task<Message> {
        let Some(real) = save::real_path(&target) else {
            self.say(format!("{}: its folder doesn't exist", target.display()), true);
            return Task::none();
        };
        let Some(real_str) = real.to_str().map(str::to_owned) else {
            self.say("a save as root needs a UTF-8 path", true);
            return Task::none();
        };
        let tab = &self.tabs[i];
        let id = tab.id;
        if self.saving.contains(&id) {
            self.say("already saving this tab as root", false);
            return Task::none();
        }
        let was = if same { tab.disk } else { OnDisk::read(&real) };
        let Ok(expect) = OnDisk::expect_root(was, &real) else {
            self.prompt = Some(Prompt::Changed {
                tab: i,
                root: true,
                armed: Instant::now() + ARM,
            });
            return Task::none();
        };
        self.saving.push(id);
        let rev = tab.editor.document().rev();
        self.say(
            format!("saving {} as root: answer the password prompt", tab.label()),
            false,
        );
        background(
            move || helper::client::save_as_root(&real_str, &bytes, expect),
            move |result| Message::RootSaved {
                tab: id,
                rev,
                path: target,
                result,
            },
        )
    }

    pub fn root_saved(
        &mut self,
        id: u64,
        rev: u64,
        path: PathBuf,
        result: Result<helper::write::Seen, helper::client::SaveError>,
    ) -> Task<Message> {
        self.saving.retain(|t| *t != id);
        let Some(i) = self.index_of(id) else {
            return Task::none();
        };
        match result {
            Ok(new) => {
                let same = self.tabs[i].path.as_deref() == Some(path.as_path());
                if !same && self.tabs[i].path.is_some() {
                    self.say(format!("saved a copy as {} (as root)", path.display()), false);
                    return Task::none();
                }
                let disk = OnDisk::after_root(&path, new);
                let t = &mut self.tabs[i];
                t.path = Some(path);
                t.draft = None;
                t.disk = disk;
                let current = t.editor.document().rev() == rev;
                if current {
                    t.editor.mark_saved();
                }
                t.refresh_facts(&self.home, &self.config);
                let name = t.label();
                if current {
                    self.say(format!("saved {name} as root"), false);
                } else {
                    self.say(
                        format!("saved {name} as root as it was when you saved; later changes aren't saved"),
                        false,
                    );
                }
                let check = self.check(i);
                Task::batch([check, self.after_saves()])
            }
            Err(e) if e.code == "Stale" => {
                self.prompt = Some(Prompt::Changed {
                    tab: i,
                    root: true,
                    armed: Instant::now() + ARM,
                });
                self.say(e.message, true);
                self.then = None;
                Task::none()
            }
            Err(e) => {
                let text = if e.not_authorized() {
                    "not saved: the password wasn't given".to_string()
                } else {
                    format!("not saved as root: {}", e.message)
                };
                self.say(text, true);
                self.then = None;
                Task::none()
            }
        }
    }

    /// Starts the check on save for tab `i`, if its kind has one.
    pub fn check(&mut self, i: usize) -> Task<Message> {
        let t = &self.tabs[i];
        let status = t.editor.status();
        let Some(kind) = check::kind_for(t.path.as_deref(), &status.syntax, &self.config) else {
            return Task::none();
        };
        let text = t.editor.text();
        let id = t.id;
        let rev = t.editor.document().rev();
        background(
            move || check::check(kind, &text),
            move |report| Message::Checked { tab: id, rev, report },
        )
    }

    pub fn checked(&mut self, id: u64, rev: u64, report: Option<check::Report>) {
        let Some(i) = self.index_of(id) else { return };
        let t = &mut self.tabs[i];
        if t.editor.document().rev() != rev {
            // The text moved on: its marks would point at the wrong lines.
            t.check = None;
            t.editor.set_marks(Vec::new());
            return;
        }
        let marks = report
            .as_ref()
            .and_then(|r| r.line)
            .map(|line| {
                vec![Mark {
                    line,
                    kind: MarkKind::Error,
                }]
            })
            .unwrap_or_default();
        t.editor.set_marks(marks);
        t.check = report;
    }

    /// `g e`: to the line the last check marked.
    pub fn goto_error(&mut self) {
        let t = self.tab_mut();
        match t
            .check
            .as_ref()
            .and_then(|r| r.line.map(|l| (l, r.col.unwrap_or(0))))
        {
            Some((l, c)) => {
                let len = t.editor.document().line_len(l);
                t.editor.goto(l, c.min(len));
            }
            None => self.say("no check failed in this tab", false),
        }
    }

    /// `g d`: this text in a new draft tab.
    pub fn copy_to_draft(&mut self) {
        let t = self.tab();
        let text = t.editor.text();
        let name = format!("draft of {}", t.label());
        let syntax = Some(t.editor.status().syntax);
        self.new_draft(text, name, syntax);
        self.say("a draft: :w <path> saves it", false);
    }

    /// `g s`: finds the option that writes this store file in the CakeOS source.
    pub fn nix_source(&mut self) -> Task<Message> {
        let Some(store) = self.tab().store.clone() else {
            self.say("this file isn't from the Nix store", false);
            return Task::none();
        };
        let Some(w) = store.writer else {
            self.say("the links don't say which option wrote this file", false);
            return Task::none();
        };
        let option = w.option().to_string();
        let root = self.source.clone();
        if !root.is_dir() {
            self.say(format!("no CakeOS source at {}", root.display()), true);
            return Task::none();
        }
        self.say(format!("looking for {option} in {}", root.display()), false);
        background(move || origin::find_option(&root, &option), {
            let option = w.option().to_string();
            move |found| Message::Found { option, found }
        })
    }

    pub fn found(&mut self, option: String, found: Option<origin::Found>) {
        match found {
            Some(f) => {
                self.open(&f.file, Some((f.line + 1, 1)));
                self.say(format!("{option} is set here"), false);
            }
            None => self.say(format!("{option} isn't in {}", self.source.display()), true),
        }
    }

    /// `:q`, Ctrl+W, `q!`: closes tab `i`, asking first when it has unsaved words.
    pub fn close(&mut self, i: usize, force: bool) -> Task<Message> {
        if !force && self.tabs[i].unsaved() {
            self.prompt = Some(Prompt::Leave {
                tabs: vec![i],
                names: vec![self.tabs[i].label()],
                after: After::CloseTab(i),
                armed: Instant::now() + ARM,
            });
            return Task::none();
        }
        self.tabs.remove(i);
        if self.tabs.is_empty() {
            return iced::exit();
        }
        if self.active >= self.tabs.len() || self.active > i {
            self.active = self.active.saturating_sub(1).min(self.tabs.len() - 1);
        }
        Task::none()
    }

    /// `:qa`, Ctrl+Q, the window's close button.
    pub fn quit(&mut self, force: bool) -> Task<Message> {
        let unsaved: Vec<usize> = (0..self.tabs.len()).filter(|i| self.tabs[*i].unsaved()).collect();
        if force || unsaved.is_empty() {
            return iced::exit();
        }
        self.active = unsaved[0];
        self.prompt = Some(Prompt::Leave {
            names: unsaved.iter().map(|i| self.tabs[*i].label()).collect(),
            tabs: unsaved,
            after: After::Quit,
            armed: Instant::now() + ARM,
        });
        Task::none()
    }

    /// The leave question's `s`: saves each tab, then closes or quits once all are saved. A
    /// tab that needs root or a name stops there and says so.
    pub fn save_then(&mut self, tabs: Vec<usize>, after: After) -> Task<Message> {
        self.then = Some(after);
        let mut tasks = Vec::new();
        for i in tabs {
            if self.tabs[i].path.is_none() {
                self.active = i;
                self.then = None;
                self.prompt = Some(Prompt::command("w "));
                self.say(
                    format!("{} needs a name first: :w <path>", self.tabs[i].label()),
                    true,
                );
                return Task::batch(tasks);
            }
            let root = matches!(self.tabs[i].access, Access::RootOnly { .. });
            tasks.push(self.write(i, None, root));
            if self.tabs[i].unsaved() && !self.saving.contains(&self.tabs[i].id) {
                // The save didn't happen (refused, changed on disk): stay.
                self.active = i;
                self.then = None;
                return Task::batch(tasks);
            }
        }
        tasks.push(self.after_saves());
        Task::batch(tasks)
    }

    /// Runs what a leave question asked for once nothing is unsaved or saving.
    fn after_saves(&mut self) -> Task<Message> {
        let Some(after) = self.then else {
            return Task::none();
        };
        if !self.saving.is_empty() {
            return Task::none();
        }
        match after {
            After::Quit => {
                if self.tabs.iter().any(|t| t.unsaved()) {
                    return Task::none();
                }
                self.then = None;
                iced::exit()
            }
            After::CloseTab(i) => {
                self.then = None;
                if i < self.tabs.len() && !self.tabs[i].unsaved() {
                    return self.close(i, true);
                }
                Task::none()
            }
        }
    }

    /// `%s/a/b/`: every match, as one undo step.
    pub fn substitute(&mut self, pattern: String, replacement: String, case: bool, regex: bool) {
        let e = &mut self.tab_mut().editor;
        e.set_find(Query {
            pattern,
            regex,
            case,
            word: false,
        });
        e.find_accept();
        if let Some(err) = e.find_error().map(str::to_owned) {
            self.say(err, true);
            return;
        }
        match self.tab_mut().editor.replace_all(&replacement) {
            Ok(0) => self.say("no match", false),
            Ok(n) => self.say(format!("replaced {n}"), false),
            Err(r) => self.say(r.to_string(), true),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paths_and_lines() {
        let cwd = Path::new("/w");
        let home = Path::new("/home/u");
        assert_eq!(expand("~/a/../b", cwd, home), PathBuf::from("/home/u/b"));
        assert_eq!(expand("./x", cwd, home), PathBuf::from("/w/x"));
        assert_eq!(expand("/etc/hosts", cwd, home), PathBuf::from("/etc/hosts"));
        assert_eq!(
            split_line("/no/such/file.rs:12"),
            ("/no/such/file.rs".into(), Some((12, 1)))
        );
        assert_eq!(
            split_line("/no/such/file.rs:12:5"),
            ("/no/such/file.rs".into(), Some((12, 5)))
        );
        assert_eq!(split_line("/no/such/file.rs"), ("/no/such/file.rs".into(), None));
        assert_eq!(split_line("a:b:3"), ("a:b".into(), Some((3, 1))));
    }
}
