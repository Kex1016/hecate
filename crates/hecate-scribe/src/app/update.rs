//! Messages: the editor's inputs and events, keys while the prompt line has them, the bars'
//! buttons, and what background work reports.

use std::time::Instant;

use haiiro_iced::iced::{self, Task};
use hecate_keys::{Action as KeyAction, Key, KeyCode};

use crate::widget::keys::from_iced;
use crate::widget::{Event, Input, Settings, Whitespace};

use super::command::{self, Cmd, SetOpt};
use super::files::{expand, split_line};
use super::pad;
use super::prompt::{After, Field, Find, Line, Prompt};
use super::tab::Access;
use super::{App, Bar, Message};

/// The `:` line keeps this many lines of history.
const HISTORY: usize = 100;

impl App {
    pub fn update(&mut self, message: Message) -> Task<Message> {
        match message {
            Message::Scribe(input) => self.editor_input(input),
            Message::Key {
                key,
                modified,
                mods,
                text,
                repeat,
            } => {
                let Some(k) = from_iced(&key, &modified, mods) else {
                    return Task::none();
                };
                self.key(k, text, repeat)
            }
            Message::TabClick(i) => {
                if i < self.tabs.len() {
                    self.active = i;
                }
                Task::none()
            }
            Message::Bar(b) => self.bar(b),
            Message::Checked { tab, rev, report } => {
                self.checked(tab, rev, report);
                Task::none()
            }
            Message::RootSaved {
                tab,
                rev,
                path,
                result,
            } => self.root_saved(tab, rev, path, result),
            Message::Found { option, found } => {
                self.found(option, found);
                Task::none()
            }
            Message::PasteText(text) => {
                if let (Some(t), Some(line)) = (text, self.prompt_line()) {
                    line.insert(&t.replace(['\n', '\r'], " "));
                    return self.prompt_changed();
                }
                Task::none()
            }
            Message::Route(r) => self.route(r),
            Message::Tick => {
                if self.notice.as_ref().is_some_and(|n| Instant::now() >= n.until) {
                    self.notice = None;
                }
                Task::none()
            }
            Message::CloseRequested => self.quit(false),
            Message::Opened(id) => {
                self.window = id;
                Task::none()
            }
            Message::Resized(s) => {
                self.size = s;
                Task::none()
            }
            Message::Nothing => Task::none(),
        }
    }

    fn editor_input(&mut self, input: Input) -> Task<Message> {
        let up = self.tab_mut().editor.update(input);
        let mut tasks = vec![up.task.map(Message::Scribe)];
        for e in up.events {
            tasks.push(self.editor_event(e));
        }
        Task::batch(tasks)
    }

    fn editor_event(&mut self, e: Event) -> Task<Message> {
        match e {
            // A failed check's mark stays until the next save checks again (the ScribeInsert
            // board edits on the marked line).
            Event::Changed => Task::none(),
            Event::Find { backwards } => {
                self.prompt = Some(Prompt::Find(Find::new(backwards)));
                self.preview = None;
                Task::none()
            }
            Event::Refused(r) => {
                let hint = if self.tab().store.is_some() {
                    ": g d copies it to a draft"
                } else {
                    ""
                };
                self.say(format!("{r}{hint}"), false);
                Task::none()
            }
            Event::Command(a) => self.app_command(&a),
        }
    }

    fn app_command(&mut self, a: &KeyAction) -> Task<Message> {
        match a.name.as_str() {
            "command" => {
                self.prompt = Some(Prompt::command(""));
                Task::none()
            }
            "write" => {
                let root = matches!(self.tab().access, Access::RootOnly { .. }) && a.flag("root");
                self.write(self.active, None, root)
            }
            "quit" => {
                if a.flag("all") {
                    self.quit(false)
                } else {
                    self.close(self.active, false)
                }
            }
            "goto-line" => {
                self.prompt = Some(Prompt::Goto {
                    line: Line::default(),
                });
                Task::none()
            }
            "help" => {
                self.help = Some(0);
                Task::none()
            }
            "tab-create" => {
                self.new_draft(String::new(), "draft".into(), None);
                Task::none()
            }
            "tab-close" => self.close(self.active, false),
            "tab-switch" => {
                let n: i64 = a.arg(0).and_then(|s| s.parse().ok()).unwrap_or(0);
                self.switch(n, a.flag("relative"));
                Task::none()
            }
            "edit" => {
                self.prompt = Some(Prompt::command("e "));
                Task::none()
            }
            "goto-error" => {
                self.goto_error();
                Task::none()
            }
            "nix-source" => self.nix_source(),
            "draft" => {
                self.copy_to_draft();
                Task::none()
            }
            other => {
                self.say(format!("{other}: not a Scribe command"), true);
                Task::none()
            }
        }
    }

    pub fn switch(&mut self, n: i64, relative: bool) {
        let len = self.tabs.len() as i64;
        let to = if relative {
            (self.active as i64 + n).rem_euclid(len)
        } else {
            n
        };
        if (0..len).contains(&to) {
            self.active = to as usize;
        }
    }

    fn bar(&mut self, b: Bar) -> Task<Message> {
        match b {
            Bar::SaveRoot => self.write(self.active, None, true),
            Bar::SaveCopy => {
                self.prompt = Some(Prompt::command("w ~/"));
                Task::none()
            }
            Bar::Source => self.nix_source(),
            Bar::Draft => {
                self.copy_to_draft();
                Task::none()
            }
            Bar::GotoError => {
                self.goto_error();
                Task::none()
            }
            Bar::LeaveSave | Bar::LeaveDiscard | Bar::Overwrite | Bar::Reload | Bar::Stay => {
                self.answer(b, true)
            }
            Bar::ReplaceOne | Bar::ReplaceAll | Bar::Skip => {
                let k = match b {
                    Bar::ReplaceOne => Key::new(KeyCode::Enter, Default::default()),
                    Bar::ReplaceAll => Key::new(KeyCode::Char('a'), Default::default()),
                    _ => Key::new(KeyCode::Char('n'), Default::default()),
                };
                if let Some(Prompt::Find(f)) = &mut self.prompt
                    && f.field == Field::Find
                {
                    f.field = Field::Step;
                }
                if let Some(Prompt::Find(f)) = &mut self.prompt
                    && f.field == Field::Replace
                    && b != Bar::ReplaceOne
                {
                    f.field = Field::Step;
                }
                self.find_key(k, None)
            }
            Bar::ToggleRegex | Bar::ToggleCase | Bar::ToggleWord => {
                if let Some(Prompt::Find(f)) = &mut self.prompt {
                    match b {
                        Bar::ToggleRegex => f.regex = !f.regex,
                        Bar::ToggleCase => f.case = !f.case,
                        _ => f.word = !f.word,
                    }
                }
                self.prompt_changed()
            }
        }
    }

    /// A question's answer (a key or a button). Keys wait for the arming delay; a click is
    /// deliberate and doesn't.
    fn answer(&mut self, b: Bar, clicked: bool) -> Task<Message> {
        let Some(p) = self.prompt.clone() else {
            return Task::none();
        };
        if b == Bar::Stay {
            self.prompt = None;
            return Task::none();
        }
        if !clicked && !p.armed(Instant::now()) {
            return Task::none();
        }
        match (p, b) {
            (Prompt::Leave { tabs, after, .. }, Bar::LeaveSave) => {
                self.prompt = None;
                self.save_then(tabs, after)
            }
            (Prompt::Leave { after, .. }, Bar::LeaveDiscard) => {
                self.prompt = None;
                match after {
                    After::Quit => iced::exit(),
                    After::CloseTab(i) => self.close(i, true),
                }
            }
            (Prompt::Changed { tab, root, .. }, Bar::Overwrite) => {
                self.prompt = None;
                self.overwrite(tab, root)
            }
            (Prompt::Changed { tab, .. }, Bar::Reload) => {
                self.prompt = None;
                self.reload(tab);
                Task::none()
            }
            _ => Task::none(),
        }
    }

    /// The prompt's line being typed, if it has one.
    fn prompt_line(&mut self) -> Option<&mut Line> {
        match &mut self.prompt {
            Some(Prompt::Command { line, .. }) | Some(Prompt::Goto { line }) => Some(line),
            Some(Prompt::Find(f)) => match f.field {
                Field::Find => Some(&mut f.find),
                Field::Replace => Some(&mut f.replace),
                Field::Step => None,
            },
            _ => None,
        }
    }

    /// The prompt's text changed: the search follows the find field, the preview the
    /// replacement.
    fn prompt_changed(&mut self) -> Task<Message> {
        let Some(Prompt::Find(f)) = &self.prompt else {
            return Task::none();
        };
        let query = f.query();
        let template = f.replace.text.clone();
        let replacing = f.replacing();
        let e = &mut self.tabs[self.active].editor;
        if query.pattern.is_empty() {
            e.find_cancel();
            self.preview = None;
        } else {
            e.set_find(query);
            self.preview = if replacing {
                e.replace_preview(&template)
            } else {
                None
            };
        }
        Task::none()
    }

    /// Keys the editor didn't take: the prompt line's, the help's, the questions'.
    fn key(&mut self, k: Key, text: Option<String>, repeat: bool) -> Task<Message> {
        if self.help.is_some() {
            return self.help_key(&k);
        }
        let Some(p) = &self.prompt else {
            return Task::none();
        };
        match p {
            Prompt::Leave { .. } | Prompt::Changed { .. } => {
                if repeat {
                    return Task::none();
                }
                let b = match (&k.code, p) {
                    (KeyCode::Esc, _) => Bar::Stay,
                    (KeyCode::Char('s'), Prompt::Leave { .. }) => Bar::LeaveSave,
                    (KeyCode::Char('d'), Prompt::Leave { .. }) => Bar::LeaveDiscard,
                    (KeyCode::Char('y'), Prompt::Changed { .. }) => Bar::Overwrite,
                    (KeyCode::Char('r'), Prompt::Changed { .. }) => Bar::Reload,
                    _ => return Task::none(),
                };
                self.answer(b, false)
            }
            Prompt::Find(_) => self.find_key(k, text),
            Prompt::Command { .. } | Prompt::Goto { .. } => self.line_key(k, text),
        }
    }

    fn help_key(&mut self, k: &Key) -> Task<Message> {
        let n = self.tab().editor.keymap().help(self.tab().editor.section()).len();
        let h = self.help.get_or_insert(0);
        match k.code {
            KeyCode::Esc | KeyCode::Char('q') | KeyCode::Char('~') | KeyCode::F(1) => self.help = None,
            KeyCode::Char('j') | KeyCode::Down => *h = (*h + 1).min(n.saturating_sub(1)),
            KeyCode::Char('k') | KeyCode::Up => *h = h.saturating_sub(1),
            KeyCode::PageDown | KeyCode::Char('d') if k.code == KeyCode::PageDown || k.mods.ctrl => {
                *h = (*h + 15).min(n.saturating_sub(1))
            }
            KeyCode::PageUp | KeyCode::Char('u') if k.code == KeyCode::PageUp || k.mods.ctrl => {
                *h = h.saturating_sub(15)
            }
            _ => {}
        }
        Task::none()
    }

    /// Editing keys shared by every line; true when the key was one.
    fn edit_line(line: &mut Line, k: &Key, text: Option<&str>) -> bool {
        match (&k.code, k.mods.ctrl) {
            (KeyCode::Left, _) => line.left(),
            (KeyCode::Right, _) => line.right(),
            (KeyCode::Home, _) | (KeyCode::Char('a'), true) => line.home(),
            (KeyCode::End, _) | (KeyCode::Char('e'), true) => line.end(),
            (KeyCode::Backspace, _) | (KeyCode::Char('h'), true) => line.backspace(),
            (KeyCode::Delete, _) => line.delete(),
            (KeyCode::Char('w'), true) => line.kill_word(),
            (KeyCode::Char('u'), true) => line.kill_start(),
            (KeyCode::Char(_), false) if !k.mods.alt => {
                if let Some(t) = text.filter(|t| !t.chars().any(char::is_control)) {
                    line.insert(t);
                } else if let KeyCode::Char(c) = k.code {
                    line.insert(&c.to_string());
                }
            }
            _ => return false,
        }
        true
    }

    fn line_key(&mut self, k: Key, text: Option<String>) -> Task<Message> {
        let Some(p) = &mut self.prompt else {
            return Task::none();
        };
        match k.code {
            KeyCode::Esc => {
                self.prompt = None;
                return Task::none();
            }
            KeyCode::Enter => {
                let p = self.prompt.take();
                return match p {
                    Some(Prompt::Command { line, .. }) => self.run_command(line.text),
                    Some(Prompt::Goto { line }) => {
                        match line.text.trim().parse::<usize>() {
                            Ok(n) => self.tab_mut().editor.goto(n.saturating_sub(1), 0),
                            Err(_) if line.text.trim().is_empty() => {}
                            Err(_) => self.say("a line number", true),
                        }
                        Task::none()
                    }
                    _ => Task::none(),
                };
            }
            KeyCode::Char('v') if k.mods.ctrl => {
                return iced::clipboard::read().map(Message::PasteText);
            }
            _ => {}
        }
        match p {
            Prompt::Command { line, history } => match k.code {
                KeyCode::Up | KeyCode::Down => {
                    if self.history.is_empty() {
                        return Task::none();
                    }
                    let last = self.history.len() - 1;
                    let at = match (*history, k.code) {
                        (None, KeyCode::Up) => Some(last),
                        (Some(i), KeyCode::Up) => Some(i.saturating_sub(1)),
                        (Some(i), KeyCode::Down) if i < last => Some(i + 1),
                        _ => None,
                    };
                    *history = at;
                    line.set(at.map(|i| self.history[i].clone()).unwrap_or_default());
                }
                KeyCode::Tab => {
                    let done = complete(&line.text, &self.cwd, &self.home);
                    if let Some(t) = done {
                        line.set(t);
                    }
                }
                KeyCode::Backspace if line.text.is_empty() => self.prompt = None,
                _ => {
                    Self::edit_line(line, &k, text.as_deref());
                }
            },
            Prompt::Goto { line } => {
                if k.code == KeyCode::Backspace && line.text.is_empty() {
                    self.prompt = None;
                } else if matches!(k.code, KeyCode::Char(c) if !c.is_ascii_digit()) && !k.mods.ctrl {
                    // digits only
                } else {
                    Self::edit_line(line, &k, text.as_deref());
                }
            }
            _ => {}
        }
        Task::none()
    }

    fn find_key(&mut self, k: Key, text: Option<String>) -> Task<Message> {
        let Some(Prompt::Find(f)) = &mut self.prompt else {
            return Task::none();
        };
        // The switches, from any field.
        if k.mods.alt {
            match k.code {
                KeyCode::Char('r') => f.regex = !f.regex,
                KeyCode::Char('c') => f.case = !f.case,
                KeyCode::Char('w') => f.word = !f.word,
                KeyCode::Char('a') => return self.replace_all_from_prompt(),
                _ => return Task::none(),
            }
            return self.prompt_changed();
        }
        if k.code == KeyCode::Char('v') && k.mods.ctrl {
            return iced::clipboard::read().map(Message::PasteText);
        }
        match (f.field, &k.code) {
            (_, KeyCode::Esc) => {
                // Matches stay lit until Esc in the editor; the cursor stays on the match.
                self.tab_mut().editor.find_accept();
                self.prompt = None;
                self.preview = None;
                Task::none()
            }
            (Field::Find, KeyCode::Enter) => {
                if f.replace.text.is_empty() {
                    self.tab_mut().editor.find_accept();
                    self.prompt = None;
                    self.preview = None;
                    return Task::none();
                }
                f.field = Field::Step;
                self.prompt_changed()
            }
            (Field::Find, KeyCode::Tab) | (Field::Step, KeyCode::Tab) | (Field::Step, KeyCode::Char('i')) => {
                f.field = Field::Replace;
                self.prompt_changed()
            }
            (Field::Replace, KeyCode::Tab) => {
                f.field = Field::Find;
                Task::none()
            }
            (Field::Replace, KeyCode::Enter) | (Field::Step, KeyCode::Enter) => {
                if k.mods.ctrl {
                    return self.replace_all_from_prompt();
                }
                f.field = Field::Step;
                let template = f.replace.text.clone();
                match self.tab_mut().editor.replace_current(&template) {
                    Ok(true) => {
                        if let Some(Prompt::Find(f)) = &mut self.prompt {
                            f.replaced += 1;
                        }
                    }
                    Ok(false) => self.say("no match left", false),
                    Err(r) => self.say(r.to_string(), true),
                }
                self.prompt_changed()
            }
            (Field::Step, KeyCode::Char('a')) => self.replace_all_from_prompt(),
            (Field::Step, KeyCode::Char('n')) => {
                let up = self.tab_mut().editor.run_text("find-next");
                let _ = up.events;
                Task::batch([up.task.map(Message::Scribe), self.prompt_changed()])
            }
            (Field::Step, KeyCode::Char('N')) => {
                let up = self.tab_mut().editor.run_text("find-prev");
                Task::batch([up.task.map(Message::Scribe), self.prompt_changed()])
            }
            (Field::Step, KeyCode::Char('u')) => {
                if f.replaced == 0 {
                    self.say("nothing replaced from here yet", false);
                    return Task::none();
                }
                f.replaced -= 1;
                let up = self.tab_mut().editor.run_text("undo");
                Task::batch([up.task.map(Message::Scribe), self.prompt_changed()])
            }
            (Field::Step, _) => Task::none(),
            (Field::Find, KeyCode::Up) | (Field::Find, KeyCode::Down) => Task::none(),
            (Field::Find, _) => {
                if Self::edit_line(&mut f.find, &k, text.as_deref()) {
                    self.prompt_changed()
                } else {
                    Task::none()
                }
            }
            (Field::Replace, _) => {
                if Self::edit_line(&mut f.replace, &k, text.as_deref()) {
                    self.prompt_changed()
                } else {
                    Task::none()
                }
            }
        }
    }

    fn replace_all_from_prompt(&mut self) -> Task<Message> {
        let Some(Prompt::Find(f)) = &self.prompt else {
            return Task::none();
        };
        let template = f.replace.text.clone();
        match self.tab_mut().editor.replace_all(&template) {
            Ok(0) => self.say("no match", false),
            Ok(n) => self.say(format!("replaced {n}: u undoes them all"), false),
            Err(r) => self.say(r.to_string(), true),
        }
        self.tab_mut().editor.find_accept();
        self.prompt = None;
        self.preview = None;
        Task::none()
    }

    /// Runs a `:` line.
    pub fn run_command(&mut self, line: String) -> Task<Message> {
        let trimmed = line.trim().to_string();
        if !trimmed.is_empty() {
            self.history.retain(|h| *h != trimmed);
            self.history.push(trimmed.clone());
            if self.history.len() > HISTORY {
                self.history.remove(0);
            }
        }
        let cmd = match command::parse(&trimmed) {
            Ok(c) => c,
            Err(e) if e.is_empty() => return Task::none(),
            Err(e) => {
                self.say(e, true);
                return Task::none();
            }
        };
        let i = self.active;
        match cmd {
            Cmd::Write { path, root } => self.write(i, path.as_deref(), root),
            Cmd::WriteQuit => {
                if !self.tab().unsaved() {
                    return self.close(i, false);
                }
                self.save_then(vec![i], After::CloseTab(i))
            }
            Cmd::WriteAll => {
                let tasks: Vec<_> = (0..self.tabs.len())
                    .filter(|j| self.tabs[*j].unsaved() && self.tabs[*j].path.is_some())
                    .collect::<Vec<_>>()
                    .into_iter()
                    .map(|j| {
                        let root = matches!(self.tabs[j].access, Access::RootOnly { .. });
                        self.write(j, None, root)
                    })
                    .collect();
                Task::batch(tasks)
            }
            Cmd::WriteQuitAll => {
                let unsaved: Vec<usize> = (0..self.tabs.len()).filter(|j| self.tabs[*j].unsaved()).collect();
                if unsaved.is_empty() {
                    return iced::exit();
                }
                self.save_then(unsaved, After::Quit)
            }
            Cmd::Close { force } => self.close(i, force),
            Cmd::QuitAll { force } => self.quit(force),
            Cmd::Edit {
                path: None,
                force: true,
            } => {
                self.reload(i);
                Task::none()
            }
            Cmd::Edit {
                path: None,
                force: false,
            } => {
                self.prompt = Some(Prompt::command("e "));
                Task::none()
            }
            Cmd::Edit { path: Some(p), .. } | Cmd::TabNew(Some(p)) => {
                let (file, at) = split_line(&p);
                let path = expand(&file, &self.cwd, &self.home);
                self.open(&path, at);
                Task::none()
            }
            Cmd::TabNew(None) => {
                self.new_draft(String::new(), "draft".into(), None);
                Task::none()
            }
            Cmd::TabNext => {
                self.switch(1, true);
                Task::none()
            }
            Cmd::TabPrev => {
                self.switch(-1, true);
                Task::none()
            }
            Cmd::Goto(n) => {
                self.tab_mut().editor.goto(n - 1, 0);
                Task::none()
            }
            Cmd::Set(opts) => {
                for o in opts {
                    self.set(o);
                }
                Task::none()
            }
            Cmd::Syntax(name) => {
                if !self.tab_mut().editor.set_syntax(&name) {
                    self.say(format!("no syntax called {name}"), true);
                }
                Task::none()
            }
            Cmd::Substitute {
                pattern,
                replacement,
                case,
                regex,
            } => {
                self.substitute(pattern, replacement, case, regex);
                Task::none()
            }
            Cmd::NoHighlight => {
                let up = self.tab_mut().editor.run_text("escape");
                up.task.map(Message::Scribe)
            }
            Cmd::Draft => {
                self.copy_to_draft();
                Task::none()
            }
            Cmd::Help => {
                self.help = Some(0);
                Task::none()
            }
        }
    }

    fn set(&mut self, o: SetOpt) {
        let t = self.tab_mut();
        let mut s: Settings = t.editor.settings().clone();
        match o {
            SetOpt::Wrap(w) => {
                t.editor.set_wrap(w);
                return;
            }
            SetOpt::Numbers(n) => s.line_numbers = n,
            SetOpt::Modal(m) => s.modal = m,
            SetOpt::Scrolloff(n) => s.scrolloff = n,
            SetOpt::Whitespace(w) => {
                s.whitespace = match w.as_str() {
                    "none" => Whitespace::None,
                    "all" => Whitespace::All,
                    _ => Whitespace::Trailing,
                }
            }
            SetOpt::ReadOnly(on) => {
                if on {
                    if !t.editor.document().is_read_only() {
                        t.editor
                            .set_read_only(Some("read-only (:set noro lifts it)".into()));
                        t.held = true;
                    }
                } else if t.held {
                    t.editor.set_read_only(None);
                    t.held = false;
                } else if t.editor.document().is_read_only() {
                    let why = t
                        .editor
                        .document()
                        .read_only()
                        .map(|r| r.to_string())
                        .unwrap_or_default();
                    self.say(format!("stays read-only: {why}"), true);
                }
                return;
            }
        }
        t.editor.set_settings(s);
    }

    /// What the shell's pad route says.
    pub fn route(&mut self, r: haiiro_iced::pad::route::Routed) -> Task<Message> {
        use haiiro_iced::pad::{Cmd, route::Routed};
        match r {
            Routed::On(kind) => self.pad = pad::PadView { on: true, kind },
            Routed::Off => self.pad.on = false,
            // B leaves an open prompt (find) before it closes the tab
            Routed::Cmd(Cmd::B) if self.prompt.is_some() => self.prompt = None,
            Routed::Cmd(cmd) if self.pad.on => {
                if let Some(a) = pad::action(&cmd) {
                    return self.pad_action(a);
                }
            }
            Routed::Cmd(_) | Routed::Stick(..) | Routed::View | Routed::LetGo => {}
        }
        Task::none()
    }

    /// A pad command, through the reading layout.
    pub fn pad_action(&mut self, a: pad::Action) -> Task<Message> {
        match a {
            pad::Action::Scroll(rows) => {
                self.tab_mut().editor.scroll_by(rows);
                Task::none()
            }
            pad::Action::NextMatch => self
                .tab_mut()
                .editor
                .run_text("find-next")
                .task
                .map(Message::Scribe),
            pad::Action::Find => {
                self.prompt = Some(Prompt::Find(Find::new(false)));
                Task::none()
            }
            pad::Action::CopyLine => self
                .tab_mut()
                .editor
                .run_text("yank --line")
                .task
                .map(Message::Scribe),
            pad::Action::EditHere => {
                if self.tab().editor.document().is_read_only() {
                    self.say("read-only here", false);
                    return Task::none();
                }
                self.tab_mut()
                    .editor
                    .run_text("insert --eol")
                    .task
                    .map(Message::Scribe)
            }
            pad::Action::Tab(d) => {
                self.switch(d as i64, true);
                Task::none()
            }
            pad::Action::Close => self.close(self.active, false),
        }
    }
}

/// Completes the `:` line: a command name, or a path after `e`, `w`, `tabe`. The longest
/// common start of what matches.
pub fn complete(text: &str, cwd: &std::path::Path, home: &std::path::Path) -> Option<String> {
    let Some((cmd, arg)) = text.split_once(' ') else {
        let hits: Vec<&str> = command::LIST
            .iter()
            .map(|(n, _)| *n)
            .filter(|n| n.starts_with(text))
            .collect();
        return common(&hits)
            .filter(|c| c.len() > text.len())
            .map(|c| if hits.len() == 1 { format!("{c} ") } else { c });
    };
    if !["e", "edit", "w", "write", "tabe", "tabnew", "tabedit", "w!"].contains(&cmd) {
        return None;
    }
    let (dir_part, stem) = match arg.rfind('/') {
        Some(i) => (&arg[..=i], &arg[i + 1..]),
        None => ("", arg),
    };
    let dir = if dir_part.is_empty() {
        cwd.to_path_buf()
    } else {
        expand(dir_part, cwd, home)
    };
    let mut names: Vec<String> = std::fs::read_dir(&dir)
        .ok()?
        .flatten()
        .filter_map(|e| {
            let n = e.file_name().to_string_lossy().into_owned();
            if !n.starts_with(stem) || (n.starts_with('.') && !stem.starts_with('.')) {
                return None;
            }
            let dir = e.file_type().is_ok_and(|t| t.is_dir())
                || (e.file_type().is_ok_and(|t| t.is_symlink()) && e.path().is_dir());
            Some(if dir { format!("{n}/") } else { n })
        })
        .collect();
    names.sort();
    let refs: Vec<&str> = names.iter().map(String::as_str).collect();
    let c = common(&refs)?;
    (c.len() > stem.len() || names.len() == 1).then(|| format!("{cmd} {dir_part}{c}"))
}

fn common(items: &[&str]) -> Option<String> {
    let first = items.first()?;
    let mut end = first.len();
    for s in &items[1..] {
        end = end.min(
            first
                .char_indices()
                .zip(s.chars())
                .take_while(|((_, a), b)| a == b)
                .last()
                .map_or(0, |((i, a), _)| i + a.len_utf8()),
        );
    }
    Some(first[..end].to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn completes_commands_and_paths() {
        let d = tempfile::tempdir().unwrap();
        std::fs::create_dir(d.path().join("modules")).unwrap();
        std::fs::write(d.path().join("flake.nix"), "").unwrap();
        std::fs::write(d.path().join("flake.lock"), "").unwrap();
        assert_eq!(complete("tabn", d.path(), d.path()).as_deref(), Some("tabnew "));
        assert_eq!(complete("e fl", d.path(), d.path()).as_deref(), Some("e flake."));
        assert_eq!(
            complete("e mo", d.path(), d.path()).as_deref(),
            Some("e modules/")
        );
        assert_eq!(complete("set w", d.path(), d.path()), None);
    }

    #[test]
    fn a_file_changed_in_place_asks_before_a_save_as_root() {
        use std::io::Write;
        let d = tempfile::tempdir().unwrap();
        let a = d.path().join("a.conf");
        std::fs::write(&a, "one\n").unwrap();
        let (mut app, _) = App::new(crate::app::Start {
            files: vec![(a.clone(), None)],
        });
        let append = |t: &str| {
            std::fs::OpenOptions::new()
                .append(true)
                .open(&a)
                .unwrap()
                .write_all(t.as_bytes())
                .unwrap()
        };
        append("two\n");
        let _ = app.write(0, None, true);
        assert!(matches!(
            app.prompt,
            Some(crate::app::prompt::Prompt::Changed { root: true, .. })
        ));
        assert!(app.saving.is_empty(), "the helper wasn't asked");
        // As the user too.
        app.prompt = None;
        let _ = app.write(0, None, false);
        assert!(matches!(
            app.prompt,
            Some(crate::app::prompt::Prompt::Changed { root: false, .. })
        ));
        assert_eq!(std::fs::read(&a).unwrap(), b"one\ntwo\n");
    }

    #[test]
    fn pad_route_commands_only_while_on() {
        use haiiro_iced::pad::{Cmd, Kind, route::Routed};
        let d = tempfile::tempdir().unwrap();
        let (a, b) = (d.path().join("a.txt"), d.path().join("b.txt"));
        std::fs::write(&a, "one\n").unwrap();
        std::fs::write(&b, "two\n").unwrap();
        let (mut app, _) = App::new(crate::app::Start {
            files: vec![(a, None), (b, None)],
        });
        let tabs = app.tabs.len();
        // not in gamepad mode: the shell sends no commands, and a stray one does nothing
        let _ = app.update(Message::Route(Routed::Cmd(Cmd::B)));
        assert_eq!(app.tabs.len(), tabs);
        let _ = app.update(Message::Route(Routed::On(Kind::X360)));
        assert!(app.pad.on);
        assert_eq!(app.pad.kind, Kind::X360);
        // Menu opens find, B leaves it before it closes anything
        let _ = app.update(Message::Route(Routed::Cmd(Cmd::Menu)));
        assert!(app.prompt.is_some());
        let _ = app.update(Message::Route(Routed::Cmd(Cmd::B)));
        assert!(app.prompt.is_none());
        assert_eq!(app.tabs.len(), tabs);
        let _ = app.update(Message::Route(Routed::Off));
        assert!(!app.pad.on);
    }
}
