//! What the context menu runs beside the file operations: Scry, the wallpaper, checksums, a new
//! file from a template, and the user's own `[[action]]` entries (menu, `:` and `action <name>`
//! in the keymap).

use std::collections::VecDeque;
use std::ffi::OsString;
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};

use hecate_satchel::core::config::UserAction;
use hecate_satchel::core::meta::Algo;
use hecate_satchel::core::open::actions::{self, Subject};
use hecate_satchel::core::open::terminal::which;
use hecate_satchel::core::vfs::Loc;

use super::model::Row;
use super::ops::{locals, spawn_detached};
use super::prompt::{InputFor, PickFor, PickItem, Prompt};
use super::{App, Event, bus};
use hecate_satchel::core::keys::Command as Cmd;

/// How many commands of one "for each file" action run at once.
const AT_ONCE: usize = 8;

/// Whether a program is on `PATH`.
pub fn installed(name: &str) -> bool {
    which(name.as_ref(), std::env::var_os("PATH").as_deref()).is_some()
}

/// What the shell takes as a wallpaper: a picture.
pub fn can_be_wallpaper(row: &Row) -> bool {
    !row.is_dir() && row.mime.starts_with("image/")
}

impl App {
    /// "open in scry": the pictures, videos and sound under the cursor or selected.
    pub fn view_in_scry(&mut self) {
        let Some(paths) = locals(&self.targets()).filter(|p| !p.is_empty()) else {
            self.say("scry opens files on disk", false);
            return;
        };
        if !installed("hecate-scry") {
            self.say("hecate-scry isn't installed", true);
            return;
        }
        let mut c = Command::new("hecate-scry");
        c.args(&paths);
        if let Err(e) = spawn_detached(c) {
            self.say(format!("hecate-scry: {e}"), true);
        }
    }

    /// "set as wallpaper": the shell does it, when it runs.
    pub fn set_wallpaper(&mut self) {
        let targets = self.targets();
        let (1, Some(Loc::Local(p))) = (targets.len(), targets.first()) else {
            self.say("pick one picture on disk", false);
            return;
        };
        if !self.row_at(&targets[0]).is_some_and(can_be_wallpaper) {
            self.say("a wallpaper is a picture", false);
            return;
        }
        let mut c = Command::new("hecate-shell");
        c.args(["msg", "wallpapers", "apply"]).arg(p);
        run("the wallpaper wasn't set".into(), vec![c]);
    }

    /// "checksums...": which one.
    pub fn ask_checksum(&mut self) {
        self.prompt = Some(Prompt::Pick {
            title: "checksum".into(),
            items: Algo::ALL
                .iter()
                .map(|a| PickItem {
                    label: a.name().into(),
                    hint: String::new(),
                    value: a.id().into(),
                })
                .collect(),
            cursor: 0,
            purpose: PickFor::Sum,
        });
    }

    /// "new from a template...": the create prompt with the first template in it, as Tab does.
    pub fn new_from_template(&mut self) {
        if self.tab().cwd.as_local().is_none() {
            self.say("new files go in folders on disk", false);
        } else if self.templates().is_empty() {
            self.say("there are no templates in ~/Templates", false);
        } else {
            self.prompt = Some(Prompt::input(
                InputFor::Create {
                    force: false,
                    template: None,
                },
                "",
            ));
            let _ = self.input_command(Cmd::Complete);
        }
    }

    /// The user's actions that apply to all of these files, by name.
    pub fn actions_for(&self, targets: &[Loc]) -> Vec<String> {
        if targets.is_empty() {
            return Vec::new();
        }
        let applies = |a: &&UserAction| self.action_applies(a, targets);
        self.cfg
            .actions
            .iter()
            .filter(applies)
            .map(|a| a.name.clone())
            .collect()
    }

    fn action_applies(&self, action: &UserAction, targets: &[Loc]) -> bool {
        targets.iter().all(|l| matches!(l, Loc::Local(_)))
            && actions::applies_to_all(
                action,
                targets.iter().filter_map(|l| {
                    Some(Subject {
                        path: l.as_local()?,
                        mime: self.row_at(l).map_or("", |r| r.mime.as_str()),
                    })
                }),
            )
    }

    /// Runs the user's action of this name on the files, or says why not. `false`: there is no
    /// such action.
    pub fn run_action(&mut self, name: &str) -> bool {
        let targets = self.targets();
        let named: Vec<UserAction> = self
            .cfg
            .actions
            .iter()
            .filter(|a| a.name == name)
            .cloned()
            .collect();
        if named.is_empty() {
            return false;
        }
        // several of one name: the one for these files
        let action = named.iter().find(|a| self.action_applies(a, &targets));
        let (Some(action), Some(files)) = (action, locals(&targets).filter(|f| !f.is_empty())) else {
            self.say(format!("{name} isn't for these files"), false);
            return true;
        };
        match self.action_commands(action, &files) {
            Ok(commands) => {
                self.say(format!("running {name}"), false);
                run(name.to_string(), commands);
            }
            Err(e) => self.say(format!("{name}: {e}"), true),
        }
        true
    }

    fn action_commands(&self, action: &UserAction, files: &[PathBuf]) -> Result<Vec<Command>, String> {
        let dir = files.first().and_then(|f| f.parent());
        let lines = actions::commands(action, files)?;
        if action.terminal {
            let opener = self.opener.as_ref();
            let t = opener
                .and_then(|o| o.terminal())
                .ok_or("no terminal found (set $TERMINAL)")?;
            return Ok(lines.iter().map(|l| t.command(dir, Some(l))).collect());
        }
        let command = |l: &Vec<OsString>| {
            let mut c = Command::new(&l[0]);
            c.args(&l[1..]);
            if let Some(d) = dir {
                c.current_dir(d);
            }
            c
        };
        Ok(lines.iter().map(command).collect())
    }
}

/// Runs the commands on a thread, a few at a time, and says so when any fails.
fn run(what: String, commands: Vec<Command>) {
    use std::os::unix::process::CommandExt;
    let all = commands.len();
    let work = move || {
        let mut running: VecDeque<Child> = VecDeque::new();
        let mut why = None;
        let mut failed = 0;
        let mut ended = |r: std::io::Result<std::process::ExitStatus>| match r {
            Ok(s) if s.success() => {}
            Ok(s) => {
                failed += 1;
                why.get_or_insert(s.to_string());
            }
            Err(e) => {
                failed += 1;
                why.get_or_insert(e.to_string());
            }
        };
        for mut c in commands {
            if running.len() >= AT_ONCE
                && let Some(mut first) = running.pop_front()
            {
                ended(first.wait());
            }
            c.stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .process_group(0);
            match c.spawn() {
                Ok(child) => running.push_back(child),
                Err(e) => ended(Err(e)),
            }
        }
        for mut c in running {
            ended(c.wait());
        }
        if let Some(why) = why {
            let n = if all > 1 {
                format!(" ({failed} of {all})")
            } else {
                String::new()
            };
            bus::send(Event::Notice(format!("{what}{n}: {why}"), true));
        }
    };
    std::thread::Builder::new()
        .name("satchel-action".into())
        .spawn(work)
        .ok();
}

#[cfg(test)]
mod tests {
    use haiiro_iced::iced::Point;
    use haiiro_iced::iced::keyboard::{Key, Modifiers, key::Named};

    use super::super::rig::Rig;
    use super::*;

    const CONFIG: &str = r#"
[[action]]
name = "Back up"
run = "cp %f %d/backup-%f.bak"

[[action]]
name = "Copy next to it"
run = "cp %f copied"
match = { glob = ["*.png"] }

[[action]]
name = "Count"
run = "sh -c 'echo $# > count' sh %F"
mode = "all"

[[action]]
name = "Broken"
run = "false %f"
"#;

    fn rig() -> Rig {
        let mut rig = Rig::new(|d| {
            for n in ["a.png", "b.png", "c.txt", "x.zip", "y.zip"] {
                std::fs::write(d.join(n), n).unwrap();
            }
            std::fs::create_dir(d.join("dir")).unwrap();
        });
        let loaded = hecate_satchel::core::config::Config::parse("test", CONFIG);
        rig.app.cfg.actions = loaded.config.actions;
        rig
    }

    fn select(rig: &mut Rig, names: &[&str]) {
        for n in names {
            let l = Loc::Local(rig.at(n));
            rig.app.tab_mut().selected.insert(l);
        }
    }

    fn labels(rig: &mut Rig) -> Vec<String> {
        rig.app.context_menu(Point::ORIGIN, true);
        let m = rig.app.menu.take().unwrap();
        m.items
            .iter()
            .filter(|i| i.enabled)
            .map(|i| i.label.clone())
            .collect()
    }

    fn pick(rig: &mut Rig, label: &str) {
        rig.app.context_menu(Point::ORIGIN, true);
        let m = rig.app.menu.as_ref().unwrap();
        let i = m.items.iter().position(|i| i.label == label).unwrap();
        let _ = rig.app.update(super::super::Message::MenuPick(i));
    }

    fn has(l: &[String], names: &[&str]) {
        for n in names {
            assert!(l.iter().any(|x| x == n), "{n} missing: {l:?}");
        }
    }

    fn hasnt(l: &[String], names: &[&str]) {
        for n in names {
            assert!(!l.iter().any(|x| x == n), "{n} offered: {l:?}");
        }
    }

    #[test]
    fn the_menu_has_what_fits_the_file() {
        let mut rig = rig();
        rig.on("a.png");
        let l = labels(&mut rig);
        has(
            &l,
            &["open in scry", "set as wallpaper", "checksums...", "compress..."],
        );
        has(&l, &["Copy next to it", "Count", "show in a terminal"]);
        hasnt(&l, &["open in scribe", "extract here"]);
        rig.on("c.txt");
        let l = labels(&mut rig);
        has(&l, &["open in scribe", "checksums...", "Count"]);
        hasnt(&l, &["open in scry", "set as wallpaper", "Copy next to it"]);
        // an archive can go into another archive
        rig.on("x.zip");
        has(
            &labels(&mut rig),
            &["extract here", "extract to...", "compress..."],
        );
        rig.on("dir");
        let l = labels(&mut rig);
        has(&l, &["compress...", "show in a terminal"]);
        hasnt(&l, &["checksums...", "open in scribe"]);
        select(&mut rig, &["x.zip", "y.zip"]);
        let l = labels(&mut rig);
        has(&l, &["extract here", "compress..."]);
        hasnt(&l, &["extract to...", "set as wallpaper"]);
        select(&mut rig, &["a.png"]);
        let l = labels(&mut rig);
        has(&l, &["compress...", "Count"]);
        hasnt(&l, &["extract here", "Copy next to it"]);
    }

    #[test]
    fn an_action_runs_from_the_menu_and_from_the_prompt() {
        let mut rig = rig();
        rig.on("a.png");
        pick(&mut rig, "Copy next to it");
        let copied = rig.at("copied");
        rig.until("the action ran", |_| {
            std::fs::read(&copied).is_ok_and(|b| b == b"a.png")
        });
        // `:` completes the names, and runs the one it holds
        select(&mut rig, &["a.png", "b.png", "c.txt"]);
        rig.keys(": C o u <Tab>");
        match &rig.app.prompt {
            Some(Prompt::Input { line, .. }) => assert_eq!(line.text, "Count"),
            p => panic!("{p:?}"),
        }
        rig.keys("<Enter>");
        let count = rig.at("count");
        rig.until("the action counted", |_| {
            std::fs::read(&count).is_ok_and(|b| b == b"3\n")
        });
    }

    #[test]
    fn an_action_that_fails_says_so() {
        let mut rig = rig();
        select(&mut rig, &["a.png", "b.png"]);
        assert!(rig.app.run_action("Broken"));
        rig.until("it is said", |a| a.notice.as_ref().is_some_and(|n| n.error));
        assert!(
            rig.notice().starts_with("Broken (2 of 2): exit status"),
            "{}",
            rig.notice()
        );
        assert!(rig.app.run_action("Copy next to it"));
        rig.app.tab_mut().selected.clear();
        rig.on("c.txt");
        assert!(rig.app.run_action("Copy next to it"));
        assert_eq!(rig.notice(), "Copy next to it isn't for these files");
        assert!(!rig.app.run_action("no such action"));
    }

    #[test]
    fn extract_and_compress_have_keys() {
        let mut rig = rig();
        select(&mut rig, &["a.png", "x.zip"]);
        rig.keys("C");
        assert!(matches!(rig.asked(), Some(InputFor::Compress(p)) if p.len() == 2));
        rig.answer("all.tar.gz");
        rig.idle();
        assert!(rig.at("all.tar.gz").is_file());
        rig.app.tab_mut().selected.clear();
        rig.until("it is listed", |a| {
            a.current()
                .is_some_and(|f| f.index_of(&"all.tar.gz".into()).is_some())
        });
        rig.on("all.tar.gz");
        rig.keys("<A-e>");
        rig.answer("out");
        rig.idle();
        assert_eq!(std::fs::read(rig.at("out/a.png")).unwrap(), b"a.png");
        rig.on("all.tar.gz");
        rig.keys("<C-e>");
        rig.idle();
        assert_eq!(std::fs::read(rig.at("all/x.zip")).unwrap(), b"x.zip");
        rig.on("c.txt");
        rig.keys("<C-e>");
        assert_eq!(rig.notice(), "there is no archive to extract here");
    }

    #[test]
    fn a_held_key_starts_one_task_and_answers_no_prompt() {
        let mut rig = rig();
        select(&mut rig, &["a.png", "x.zip"]);
        rig.keys("C");
        rig.answer("all.tar.gz");
        rig.idle();
        rig.app.tab_mut().selected.clear();
        rig.until("it is listed", |a| {
            a.current()
                .is_some_and(|f| f.index_of(&"all.tar.gz".into()).is_some())
        });
        rig.on("all.tar.gz");
        rig.hold(Key::Character("e".into()), Modifiers::CTRL);
        rig.idle();
        assert!(rig.at("all").is_dir() && !rig.at("all (1)").exists());

        // Enter picks the template and is still down when its name is asked for
        let t = rig.app.dirs.home.join("Templates");
        std::fs::create_dir_all(&t).unwrap();
        std::fs::write(t.join("letter.txt"), "Dear").unwrap();
        rig.app.context_menu(Point::ORIGIN, false);
        let m = rig.app.menu.as_mut().unwrap();
        m.cursor = m
            .items
            .iter()
            .position(|i| i.label == "new from a template...")
            .unwrap();
        rig.hold(Key::Named(Named::Enter), Modifiers::empty());
        rig.idle();
        assert!(!rig.at("letter.txt").exists());
        assert!(matches!(&rig.app.prompt, Some(Prompt::Input { line, .. }) if line.text == "letter.txt"));
        // typing and moving still repeat
        rig.hold(Key::Named(Named::Backspace), Modifiers::empty());
        assert!(matches!(&rig.app.prompt, Some(Prompt::Input { line, .. }) if line.text == ".txt"));
        rig.keys("<Esc>");
        rig.on("a.png");
        rig.hold(Key::Character("j".into()), Modifiers::empty());
        let last = rig.app.current().unwrap().len() - 1;
        assert_eq!(rig.app.tab().cursor, last);
        // the M that asks for a mark's name isn't the name
        rig.hold(Key::Character("M".into()), Modifiers::SHIFT);
        assert!(matches!(rig.app.prompt, Some(Prompt::MarkSet)));
    }

    #[test]
    fn a_new_file_starts_from_a_template() {
        let mut rig = rig();
        rig.app.new_from_template();
        assert_eq!(rig.notice(), "there are no templates in ~/Templates");
        let t = rig.app.dirs.home.join("Templates");
        std::fs::create_dir_all(&t).unwrap();
        std::fs::write(t.join("letter.txt"), "Dear").unwrap();
        rig.app.context_menu(Point::ORIGIN, false);
        let m = rig.app.menu.as_ref().unwrap();
        let i = m
            .items
            .iter()
            .position(|i| i.label == "new from a template...")
            .unwrap();
        let _ = rig.app.update(super::super::Message::MenuPick(i));
        rig.answer("to you.txt");
        rig.until("it is made", |a| {
            a.current()
                .is_some_and(|f| f.index_of(&"to you.txt".into()).is_some())
        });
        assert_eq!(std::fs::read(rig.at("to you.txt")).unwrap(), b"Dear");
    }
}
