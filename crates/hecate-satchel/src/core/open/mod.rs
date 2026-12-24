//! Opening files: which application, how to start it, what to ask first.
//!
//! The mime database and `mimeapps.list` decide, as for every other app ([`mimeapps`]); `O`
//! lists the candidates (defaults, then other apps for the type, then any app). Executables and
//! scripts ask "run, run in terminal, or open"; a `.desktop` file launches only when it is
//! executable (trusted), as in Dolphin. "Always open with" writes `hecate-mimeapps.list`.

pub mod actions;
pub mod desktop;
pub mod mimeapps;
pub mod terminal;
pub mod uri;

use std::ffi::OsString;
use std::os::unix::fs::PermissionsExt;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};

pub use desktop::{App, AppIndex};
pub use mimeapps::{Candidates, MimeApps, Writer};
pub use terminal::Terminal;

use crate::core::config::Dirs;
pub use hecate_mimeapps::ini;

/// A file to open: where it is, what it is, and the bits of its mode that matter.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FileRef {
    pub path: PathBuf,
    pub mime: String,
    /// `st_mode`.
    pub mode: u32,
    pub is_dir: bool,
}

impl FileRef {
    pub fn executable(&self) -> bool {
        !self.is_dir && self.mode & 0o111 != 0
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RunKind {
    /// A compiled program or an AppImage.
    Binary,
    /// A script with an interpreter.
    Script,
    /// An executable `.desktop` file that is not an installed application: it could be
    /// anything that arrived in an archive or a clone, so it is asked about like a program.
    /// Running it means [`Opener::launch_desktop_file`], not [`Opener::run`].
    DesktopFile,
}

/// What opening one or more files comes to.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Decision {
    /// A folder: go there.
    Navigate(PathBuf),
    /// Start this app with these files.
    Launch { app: String, files: Vec<PathBuf> },
    /// An executable file: ask whether to run it, run it in a terminal, or open it.
    Run { path: PathBuf, kind: RunKind },
    /// An executable `.desktop` file from an applications folder (an installed app): launch what
    /// it describes. Any other executable `.desktop` file is a `Run` with `RunKind::DesktopFile`.
    DesktopEntry(PathBuf),
    /// Nothing is set up for this type: show the candidates (the third tier is every app).
    Choose { mime: String, files: Vec<PathBuf> },
}

const SCRIPT_MIMES: &[&str] = &[
    "application/x-shellscript",
    "text/x-shellscript",
    "text/x-python",
    "text/x-python3",
    "text/x-perl",
    "text/x-ruby",
    "text/x-lua",
    "text/x-nushell",
    "application/x-nuscript",
    "application/x-perl",
    "application/x-ruby",
    "application/javascript",
];

const BINARY_MIMES: &[&str] = &[
    "application/x-executable",
    "application/x-pie-executable",
    "application/vnd.appimage",
    "application/x-iso9660-appimage",
    "application/x-sharedlib",
];

/// Whether a file with this type and mode is something to run (the exec bit alone is not
/// enough: a photo on a FAT stick has it too).
pub fn run_kind(file: &FileRef) -> Option<RunKind> {
    if !file.executable() {
        return None;
    }
    if BINARY_MIMES.contains(&file.mime.as_str()) {
        Some(RunKind::Binary)
    } else if SCRIPT_MIMES.contains(&file.mime.as_str()) || file.mime.ends_with("script") {
        Some(RunKind::Script)
    } else {
        None
    }
}

/// The type and its parents, most specific first: text types are `text/plain`, everything
/// is `application/octet-stream`. A caller with the shared-mime-info hierarchy passes a better
/// function to [`Opener::new`].
pub fn default_parents(mime: &str) -> Vec<String> {
    let mut out = Vec::new();
    if mime.starts_with("text/") && mime != "text/plain" {
        out.push("text/plain".to_string());
    }
    if mime != "application/octet-stream" {
        out.push("application/octet-stream".to_string());
    }
    out
}

/// Scribe's desktop entry: what Satchel opens text with by default.
pub const SCRIBE: &str = "moe.haiiro.scribe.desktop";

type Parents = Box<dyn Fn(&str) -> Vec<String> + Send + Sync>;

pub struct Opener {
    pub apps: AppIndex,
    pub mimeapps: MimeApps,
    parents: Parents,
    terminal: Option<Terminal>,
}

#[derive(Debug, thiserror::Error)]
pub enum LaunchError {
    #[error("no application `{0}`")]
    NoApp(String),
    #[error("`{0}` needs a terminal and none is installed")]
    NoTerminal(String),
    #[error("{0} is not a desktop entry")]
    NotDesktop(PathBuf),
    #[error("could not start `{program}`: {source}")]
    Spawn {
        program: String,
        #[source]
        source: std::io::Error,
    },
}

impl Opener {
    /// Reads the installed applications and every `mimeapps.list`. Scans a few hundred small
    /// files: call it off the UI thread and keep the result.
    pub fn new(dirs: &Dirs, env: &dyn Fn(&str) -> Option<OsString>, parents: Parents) -> Opener {
        let mut mimeapps = MimeApps::load(dirs, env);
        mimeapps.prefer_for_text(SCRIBE);
        Opener {
            apps: AppIndex::scan(&dirs.data_dirs(env)),
            mimeapps,
            parents,
            terminal: Terminal::detect(env),
        }
    }

    pub fn from_parts(
        apps: AppIndex,
        mimeapps: MimeApps,
        parents: Parents,
        terminal: Option<Terminal>,
    ) -> Opener {
        Opener {
            apps,
            mimeapps,
            parents,
            terminal,
        }
    }

    pub fn terminal(&self) -> Option<&Terminal> {
        self.terminal.as_ref()
    }

    fn types(&self, mime: &str) -> Vec<String> {
        (self.parents)(mime)
    }

    /// `O`: the apps for a type, in three tiers.
    pub fn candidates(&self, mime: &str) -> Candidates {
        self.mimeapps.candidates(mime, &self.types(mime), &self.apps)
    }

    /// What `o` and Enter do with these files. Files that open with the same app are one
    /// `Launch`, in the order they were given; the rest are one decision each.
    pub fn plan(&self, files: &[FileRef]) -> Vec<Decision> {
        let mut out: Vec<Decision> = Vec::new();
        for f in files {
            if f.is_dir {
                out.push(Decision::Navigate(f.path.clone()));
                continue;
            }
            if f.executable()
                && (f.mime == "application/x-desktop" || f.path.extension().is_some_and(|e| e == "desktop"))
            {
                if self.apps.iter().any(|a| a.path == f.path) {
                    out.push(Decision::DesktopEntry(f.path.clone()));
                } else {
                    out.push(Decision::Run {
                        path: f.path.clone(),
                        kind: RunKind::DesktopFile,
                    });
                }
                continue;
            }
            if let Some(kind) = run_kind(f) {
                out.push(Decision::Run {
                    path: f.path.clone(),
                    kind,
                });
                continue;
            }
            match self
                .mimeapps
                .default_app(&f.mime, &self.types(&f.mime), &self.apps)
            {
                Some(app) => {
                    if let Some(Decision::Launch { app: a, files }) = out.last_mut()
                        && *a == app.id
                    {
                        files.push(f.path.clone());
                    } else {
                        out.push(Decision::Launch {
                            app: app.id.clone(),
                            files: vec![f.path.clone()],
                        });
                    }
                }
                None => {
                    if let Some(Decision::Choose { mime, files }) = out.last_mut()
                        && *mime == f.mime
                    {
                        files.push(f.path.clone());
                    } else {
                        out.push(Decision::Choose {
                            mime: f.mime.clone(),
                            files: vec![f.path.clone()],
                        });
                    }
                }
            }
        }
        out
    }

    /// Starts an app on files. Each process is detached (its own process group, no
    /// terminal, output discarded), so closing Satchel doesn't close the app.
    pub fn launch(
        &self,
        app_id: &str,
        files: &[PathBuf],
        cwd: Option<&Path>,
    ) -> Result<Vec<Child>, LaunchError> {
        let app = self
            .apps
            .get(app_id)
            .ok_or_else(|| LaunchError::NoApp(app_id.to_string()))?;
        self.launch_app(app, files, cwd)
    }

    fn launch_app(
        &self,
        app: &App,
        files: &[PathBuf],
        cwd: Option<&Path>,
    ) -> Result<Vec<Child>, LaunchError> {
        let mut children = Vec::new();
        for argv in app.commands(files) {
            children.push(self.spawn(argv, app.terminal, cwd, &app.name)?);
        }
        Ok(children)
    }

    /// Launches an executable `.desktop` file. The caller asks first for one that is not an
    /// installed application (`RunKind::DesktopFile`).
    pub fn launch_desktop_file(&self, path: &Path) -> Result<Vec<Child>, LaunchError> {
        let text = std::fs::read_to_string(path).map_err(|_| LaunchError::NotDesktop(path.to_path_buf()))?;
        let app = App::parse("", path, &text).ok_or_else(|| LaunchError::NotDesktop(path.to_path_buf()))?;
        self.launch_app(&app, &[], path.parent())
    }

    /// Runs an executable file, in a terminal if asked.
    pub fn run(&self, path: &Path, in_terminal: bool) -> Result<Child, LaunchError> {
        let argv = vec![path.as_os_str().to_owned()];
        self.spawn(argv, in_terminal, path.parent(), &path.display().to_string())
    }

    fn spawn(
        &self,
        argv: Vec<OsString>,
        terminal: bool,
        cwd: Option<&Path>,
        name: &str,
    ) -> Result<Child, LaunchError> {
        let mut cmd = if terminal {
            let t = self
                .terminal
                .as_ref()
                .ok_or_else(|| LaunchError::NoTerminal(name.to_string()))?;
            t.command(cwd, Some(&argv))
        } else {
            let mut c = Command::new(&argv[0]);
            c.args(&argv[1..]);
            if let Some(cwd) = cwd {
                c.current_dir(cwd);
            }
            c
        };
        cmd.stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .process_group(0);
        cmd.spawn().map_err(|source| LaunchError::Spawn {
            program: argv[0].to_string_lossy().into_owned(),
            source,
        })
    }

    /// "Always open with": writes `hecate-mimeapps.list`.
    pub fn set_default(&self, dirs: &Dirs, mime: &str, app_id: &str) -> Result<(), mimeapps::WriteError> {
        Writer::new(&dirs.config).set_default(mime, app_id)
    }
}

/// A shell command from `;` and `:`: the line run by `sh -c` with the selection available as
/// `$@` and the folder as the working directory.
pub fn shell_command(line: &str, files: &[PathBuf], cwd: &Path) -> Command {
    let mut c = Command::new("sh");
    c.arg("-c").arg(line).arg("satchel");
    c.args(files);
    c.current_dir(cwd);
    c
}

/// Whether a path's mode marks it as something a script could be started from (exec bit).
pub fn has_exec_bit(path: &Path) -> bool {
    path.metadata()
        .map(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
        .unwrap_or(false)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn app(id: &str, exec: &str, mime: &[&str]) -> App {
        App {
            id: id.into(),
            path: format!("/x/{id}").into(),
            name: id.trim_end_matches(".desktop").into(),
            exec: exec.into(),
            icon: None,
            mime: mime.iter().map(|s| s.to_string()).collect(),
            terminal: false,
            hidden: false,
            try_exec: None,
        }
    }

    fn opener(defaults: &str, apps: Vec<App>, terminal: Option<Terminal>) -> Opener {
        let mf =
            mimeapps::MimeAppsFile::parse(Path::new("f"), &format!("[Default Applications]\n{defaults}"));
        Opener::from_parts(
            AppIndex::from_apps(apps),
            MimeApps::from_files(vec![mf]),
            Box::new(default_parents),
            terminal,
        )
    }

    fn f(path: &str, mime: &str, mode: u32) -> FileRef {
        FileRef {
            path: path.into(),
            mime: mime.into(),
            mode,
            is_dir: false,
        }
    }

    fn base() -> Opener {
        opener(
            "image/png=scry.desktop;\nimage/jpeg=scry.desktop;\ntext/plain=nvim.desktop;\napplication/pdf=okular.desktop;\n",
            vec![
                app("scry.desktop", "scry %F", &["image/png", "image/jpeg"]),
                app("nvim.desktop", "nvim %F", &["text/plain"]),
                app("okular.desktop", "okular %U", &["application/pdf"]),
            ],
            None,
        )
    }

    #[test]
    fn same_app_files_group_in_order() {
        let o = base();
        let plan = o.plan(&[
            f("/a/1.png", "image/png", 0o644),
            f("/a/2.jpg", "image/jpeg", 0o644),
            f("/a/n.txt", "text/plain", 0o644),
            f("/a/3.png", "image/png", 0o644),
        ]);
        assert_eq!(
            plan,
            vec![
                Decision::Launch {
                    app: "scry.desktop".into(),
                    files: vec!["/a/1.png".into(), "/a/2.jpg".into()]
                },
                Decision::Launch {
                    app: "nvim.desktop".into(),
                    files: vec!["/a/n.txt".into()]
                },
                Decision::Launch {
                    app: "scry.desktop".into(),
                    files: vec!["/a/3.png".into()]
                },
            ]
        );
    }

    #[test]
    fn parent_types_open_with_the_text_editor() {
        let o = base();
        let plan = o.plan(&[f("/a/main.rs", "text/x-rust", 0o644)]);
        assert_eq!(
            plan,
            vec![Decision::Launch {
                app: "nvim.desktop".into(),
                files: vec!["/a/main.rs".into()]
            }]
        );
    }

    #[test]
    fn folders_navigate() {
        let o = base();
        let mut d = f("/a/dir", "inode/directory", 0o755);
        d.is_dir = true;
        assert_eq!(o.plan(&[d]), vec![Decision::Navigate("/a/dir".into())]);
    }

    #[test]
    fn no_app_means_choose_and_groups_by_type() {
        let o = base();
        let plan = o.plan(&[
            f("/a/1.mkv", "video/x-matroska", 0o644),
            f("/a/2.mkv", "video/x-matroska", 0o644),
            f("/a/3.avi", "video/x-msvideo", 0o644),
        ]);
        assert_eq!(plan.len(), 2);
        assert_eq!(
            plan[0],
            Decision::Choose {
                mime: "video/x-matroska".into(),
                files: vec!["/a/1.mkv".into(), "/a/2.mkv".into()]
            }
        );
    }

    #[test]
    fn executables_ask_but_a_jpeg_with_the_x_bit_does_not() {
        let o = base();
        let plan = o.plan(&[
            f("/a/run.sh", "application/x-shellscript", 0o755),
            f("/a/prog", "application/x-pie-executable", 0o755),
            f("/a/x.AppImage", "application/vnd.appimage", 0o755),
            f("/a/fat.jpg", "image/jpeg", 0o755),
            f("/a/notrun.sh", "application/x-shellscript", 0o644),
        ]);
        assert_eq!(
            plan[0],
            Decision::Run {
                path: "/a/run.sh".into(),
                kind: RunKind::Script
            }
        );
        assert_eq!(
            plan[1],
            Decision::Run {
                path: "/a/prog".into(),
                kind: RunKind::Binary
            }
        );
        assert_eq!(
            plan[2],
            Decision::Run {
                path: "/a/x.AppImage".into(),
                kind: RunKind::Binary
            }
        );
        assert!(matches!(plan[3], Decision::Launch { .. }));
        // A script without the exec bit opens in the text editor, as a document.
        assert!(matches!(
            plan[4],
            Decision::Choose { .. } | Decision::Launch { .. }
        ));
    }

    #[test]
    fn desktop_files_launch_only_when_executable_and_installed() {
        let mut inst = app("inst.desktop", "inst", &[]);
        inst.path = "/usr/share/applications/inst.desktop".into();
        let o = opener("", vec![inst], None);
        let plan = o.plan(&[
            f(
                "/usr/share/applications/inst.desktop",
                "application/x-desktop",
                0o755,
            ),
            f("/dl/holiday.jpg.desktop", "application/x-desktop", 0o755),
            f("/a/y.desktop", "application/x-desktop", 0o644),
        ]);
        assert_eq!(
            plan[0],
            Decision::DesktopEntry("/usr/share/applications/inst.desktop".into())
        );
        // Executable but not installed: it is asked about, like a program.
        assert_eq!(
            plan[1],
            Decision::Run {
                path: "/dl/holiday.jpg.desktop".into(),
                kind: RunKind::DesktopFile
            }
        );
        // Not executable: never launched, whatever else opens it.
        assert!(!matches!(
            plan[2],
            Decision::DesktopEntry(_) | Decision::Run { .. }
        ));
    }

    #[test]
    fn candidates_use_the_parents() {
        let o = base();
        let c = o.candidates("text/x-rust");
        assert_eq!(c.defaults, ["nvim.desktop"]);
    }

    fn sh_app(id: &str, script: &str) -> App {
        // `sh -c <script> sh file`: the script sees the file as $1.
        app(id, &format!("sh -c \"{script}\" sh %f"), &["text/plain"])
    }

    #[test]
    fn launch_starts_a_detached_process_per_file() {
        let t = tempfile::tempdir().unwrap();
        let out = t.path().join("out.txt");
        let script = format!("echo $1 >> {}", out.display());
        let o = opener(
            "text/plain=w.desktop;\n",
            vec![sh_app("w.desktop", &script)],
            None,
        );
        let mut kids = o
            .launch("w.desktop", &["/a/1 x".into(), "/a/2".into()], Some(t.path()))
            .unwrap();
        assert_eq!(kids.len(), 2);
        for k in &mut kids {
            assert!(k.wait().unwrap().success());
        }
        let mut lines: Vec<String> = std::fs::read_to_string(&out)
            .unwrap()
            .lines()
            .map(String::from)
            .collect();
        lines.sort();
        assert_eq!(lines, ["/a/1 x", "/a/2"]);
        assert!(matches!(
            o.launch("nope.desktop", &[], None),
            Err(LaunchError::NoApp(_))
        ));
    }

    #[test]
    fn a_missing_program_is_a_spawn_error() {
        let o = opener("", vec![app("g.desktop", "/nonexistent/prog %f", &[])], None);
        assert!(matches!(
            o.launch("g.desktop", &["/a".into()], None),
            Err(LaunchError::Spawn { .. })
        ));
    }

    #[test]
    fn terminal_apps_need_a_terminal() {
        let mut a = app("t.desktop", "htop", &[]);
        a.terminal = true;
        let o = opener("", vec![a], None);
        assert!(matches!(
            o.launch("t.desktop", &[], None),
            Err(LaunchError::NoTerminal(_))
        ));
        assert!(matches!(
            o.run(Path::new("/bin/true"), true),
            Err(LaunchError::NoTerminal(_))
        ));
    }

    /// An executable script, written by a child `sh`: a test that forks on another thread takes a
    /// file this process has open for writing along, and such a file can't be run (ETXTBSY).
    fn write_script(path: &Path, text: &str) {
        let written = std::process::Command::new("sh")
            .args(["-c", "printf %s \"$2\" > \"$1\" && chmod 755 \"$1\"", "sh"])
            .arg(path)
            .arg(text)
            .status();
        assert!(written.unwrap().success(), "writing {}", path.display());
    }

    #[test]
    fn run_and_desktop_file_launch() {
        let t = tempfile::tempdir().unwrap();
        let marker = t.path().join("ran");
        let script = t.path().join("go.sh");
        write_script(&script, &format!("#!/bin/sh\npwd > {}\n", marker.display()));
        let o = opener("", vec![], None);
        o.run(&script, false).unwrap().wait().unwrap();
        // Run in the file's own folder.
        assert_eq!(
            std::fs::read_to_string(&marker).unwrap().trim(),
            t.path().canonicalize().unwrap().display().to_string()
        );

        let entry = t.path().join("app.desktop");
        let out2 = t.path().join("ran2");
        std::fs::write(
            &entry,
            format!(
                "[Desktop Entry]\nType=Application\nName=A\nExec=sh -c \"echo hi > {}\"\n",
                out2.display()
            ),
        )
        .unwrap();
        let mut kids = o.launch_desktop_file(&entry).unwrap();
        kids[0].wait().unwrap();
        assert_eq!(std::fs::read_to_string(&out2).unwrap().trim(), "hi");
        assert!(matches!(
            o.launch_desktop_file(&t.path().join("go.sh")),
            Err(LaunchError::NotDesktop(_))
        ));
    }

    #[test]
    fn shell_command_gets_the_files_as_arguments() {
        let t = tempfile::tempdir().unwrap();
        let out = shell_command(
            "printf '%s|' \"$@\"; pwd",
            &["/a/1".into(), "/a/2 x".into()],
            t.path(),
        )
        .output()
        .unwrap();
        let text = String::from_utf8(out.stdout).unwrap();
        assert!(text.starts_with("/a/1|/a/2 x|"), "{text}");
        assert!(
            text.trim_end()
                .ends_with(&t.path().canonicalize().unwrap().display().to_string())
        );
    }

    #[test]
    fn set_default_round_trips_through_the_cascade() {
        let t = tempfile::tempdir().unwrap();
        let d = Dirs::under(t.path());
        let o = base();
        o.set_default(&d, "image/png", "okular.desktop").unwrap();
        let env = |_: &str| None;
        let m = MimeApps::load(&d, &env);
        let apps = AppIndex::from_apps([app("okular.desktop", "o", &[])]);
        assert_eq!(
            m.default_app("image/png", &[], &apps).unwrap().id,
            "okular.desktop"
        );
    }
}
