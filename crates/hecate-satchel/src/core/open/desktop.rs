//! `.desktop` files: what an application is, which types it handles, and how to build its
//! command line for some files (the `Exec` field codes).

use std::collections::{BTreeMap, BTreeSet};
use std::ffi::{OsStr, OsString};
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};

use hecate_mimeapps::ini::{self, Ini};
use super::uri::path_to_uri;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct App {
    /// The desktop file id: `org.kde.dolphin.desktop`, `kde/foo.desktop` as `kde-foo.desktop`.
    pub id: String,
    pub path: PathBuf,
    pub name: String,
    pub exec: String,
    pub icon: Option<String>,
    pub mime: Vec<String>,
    pub terminal: bool,
    /// `NoDisplay` or `Hidden`: not offered in lists, but still a valid default.
    pub hidden: bool,
    pub try_exec: Option<String>,
}

impl App {
    /// Parses one file. `None` for anything that isn't an application (a link, a directory
    /// entry, a file with no `Exec`).
    pub fn parse(id: &str, path: &Path, text: &str) -> Option<App> {
        let ini = Ini::parse(text);
        let g = ini.group("Desktop Entry")?;
        if g.get("Type").unwrap_or("Application") != "Application" {
            return None;
        }
        let exec = ini::unescape(g.get("Exec")?);
        if exec.trim().is_empty() {
            return None;
        }
        let flag = |k: &str| g.get(k) == Some("true");
        let hidden = flag("NoDisplay") || flag("Hidden");
        Some(App {
            id: id.to_string(),
            path: path.to_path_buf(),
            name: g
                .get("Name")
                .map(ini::unescape)
                .unwrap_or_else(|| id.trim_end_matches(".desktop").to_string()),
            exec,
            icon: g.get("Icon").map(ini::unescape),
            mime: g.get("MimeType").map(ini::list).unwrap_or_default(),
            terminal: flag("Terminal"),
            hidden,
            try_exec: g.get("TryExec").map(ini::unescape),
        })
    }

    /// Whether the `Exec` line takes files at all (`%f`, `%F`, `%u`, `%U`).
    pub fn takes_files(&self) -> bool {
        self.template()
            .iter()
            .any(|a| a.contains("%f") || a.contains("%F") || a.contains("%u") || a.contains("%U"))
    }

    fn template(&self) -> Vec<String> {
        split_exec(&self.exec)
    }

    /// The command lines that open these files: one when the app takes a list (`%F`, `%U`) or
    /// takes none, one per file when it takes a single file (`%f`, `%u`). An empty `files`
    /// gives one line with the file codes dropped.
    pub fn commands(&self, files: &[PathBuf]) -> Vec<Vec<OsString>> {
        let t = self.template();
        let single = t.iter().any(|a| a.contains("%f") || a.contains("%u"))
            && !t.iter().any(|a| a.contains("%F") || a.contains("%U"));
        if single && files.len() > 1 {
            files
                .iter()
                .map(|f| expand(&t, std::slice::from_ref(f), self))
                .collect()
        } else {
            vec![expand(&t, files, self)]
        }
    }
}

/// Splits an `Exec` value into arguments: spaces separate, double quotes group, and inside
/// quotes a backslash makes the next of `"` `` ` `` `$` `\` literal.
pub fn split_exec(s: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut has = false;
    let mut quoted = false;
    let mut it = s.chars();
    while let Some(c) = it.next() {
        if quoted {
            match c {
                '"' => quoted = false,
                '\\' => match it.next() {
                    Some(n @ ('"' | '`' | '$' | '\\')) => cur.push(n),
                    Some(n) => {
                        cur.push('\\');
                        cur.push(n);
                    }
                    None => cur.push('\\'),
                },
                c => cur.push(c),
            }
        } else if c == '"' {
            quoted = true;
            has = true;
        } else if c.is_whitespace() {
            if has {
                out.push(std::mem::take(&mut cur));
                has = false;
            }
        } else {
            cur.push(c);
            has = true;
        }
    }
    if has {
        out.push(cur);
    }
    out
}

fn expand(template: &[String], files: &[PathBuf], app: &App) -> Vec<OsString> {
    let mut out: Vec<OsString> = Vec::new();
    for arg in template {
        match arg.as_str() {
            "%F" => out.extend(files.iter().map(|f| f.as_os_str().to_owned())),
            "%U" => out.extend(files.iter().map(|f| OsString::from(path_to_uri(f)))),
            "%i" => {
                if let Some(icon) = &app.icon {
                    out.push("--icon".into());
                    out.push(icon.into());
                }
            }
            _ => {
                let mut piece = OsString::new();
                let mut dropped = false;
                let bytes = arg.as_bytes();
                let mut i = 0;
                let mut lit_start = 0;
                let push_lit = |piece: &mut OsString, from: usize, to: usize| {
                    piece.push(OsStr::from_bytes(&bytes[from..to]));
                };
                while i < bytes.len() {
                    if bytes[i] == b'%' && i + 1 < bytes.len() {
                        push_lit(&mut piece, lit_start, i);
                        match bytes[i + 1] {
                            b'%' => piece.push("%"),
                            b'f' => match files.first() {
                                Some(f) => piece.push(f),
                                None => dropped = true,
                            },
                            b'u' => match files.first() {
                                Some(f) => piece.push(path_to_uri(f)),
                                None => dropped = true,
                            },
                            // Embedded list codes are not valid; join what we have.
                            b'F' => piece.push(join(files.iter().map(|f| f.as_os_str().to_owned()))),
                            b'U' => piece.push(join(files.iter().map(|f| OsString::from(path_to_uri(f))))),
                            b'c' => piece.push(&app.name),
                            b'k' => piece.push(&app.path),
                            // %i inside an argument and the deprecated codes expand to nothing.
                            _ => dropped = true,
                        }
                        i += 2;
                        lit_start = i;
                    } else {
                        i += 1;
                    }
                }
                push_lit(&mut piece, lit_start, bytes.len());
                // An argument that was only a file code and had no file is dropped whole.
                if !(dropped && piece.is_empty()) {
                    out.push(piece);
                }
            }
        }
    }
    out
}

fn join(it: impl Iterator<Item = OsString>) -> OsString {
    let mut out = OsString::new();
    for (i, s) in it.enumerate() {
        if i > 0 {
            out.push(" ");
        }
        out.push(s);
    }
    out
}

/// Every installed application, by desktop file id, from `<dir>/applications/` of each data
/// directory (earlier directories win, as the spec says).
#[derive(Clone, Debug, Default)]
pub struct AppIndex {
    apps: BTreeMap<String, App>,
}

impl AppIndex {
    pub fn scan(data_dirs: &[PathBuf]) -> AppIndex {
        let mut idx = AppIndex::default();
        for dir in data_dirs {
            let root = dir.join("applications");
            scan_dir(&root, &root, &mut idx.apps);
        }
        idx
    }

    pub fn from_apps(apps: impl IntoIterator<Item = App>) -> AppIndex {
        AppIndex {
            apps: apps.into_iter().map(|a| (a.id.clone(), a)).collect(),
        }
    }

    pub fn get(&self, id: &str) -> Option<&App> {
        self.apps.get(id)
    }

    pub fn iter(&self) -> impl Iterator<Item = &App> {
        self.apps.values()
    }

    pub fn len(&self) -> usize {
        self.apps.len()
    }

    pub fn is_empty(&self) -> bool {
        self.apps.is_empty()
    }

    /// Listed apps (not `NoDisplay`) whose `MimeType` lists one of `types`: the first type's
    /// apps first, each group by name, each app once.
    pub fn declaring<'a>(&'a self, types: &[String]) -> Vec<&'a App> {
        let mut seen = BTreeSet::new();
        let mut out = Vec::new();
        for t in types {
            let mut group: Vec<&App> = self
                .apps
                .values()
                .filter(|a| !a.hidden && a.mime.iter().any(|m| m == t))
                .collect();
            group.sort_by_cached_key(|a| a.name.to_lowercase());
            for a in group {
                if seen.insert(&a.id) {
                    out.push(a);
                }
            }
        }
        out
    }
}

fn scan_dir(root: &Path, dir: &Path, into: &mut BTreeMap<String, App>) {
    let Ok(rd) = std::fs::read_dir(dir) else { return };
    let mut entries: Vec<_> = rd.flatten().collect();
    entries.sort_by_key(|e| e.file_name());
    for e in entries {
        let path = e.path();
        let Ok(ft) = e.file_type() else { continue };
        let is_dir = ft.is_dir() || (ft.is_symlink() && path.is_dir());
        if is_dir {
            scan_dir(root, &path, into);
        } else if path.extension().is_some_and(|x| x == "desktop") {
            let Ok(rel) = path.strip_prefix(root) else {
                continue;
            };
            let id = rel
                .components()
                .map(|c| c.as_os_str().to_string_lossy().into_owned())
                .collect::<Vec<_>>()
                .join("-");
            if into.contains_key(&id) {
                continue;
            }
            if let Ok(text) = std::fs::read_to_string(&path)
                && let Some(app) = App::parse(&id, &path, &text)
            {
                into.insert(id, app);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn app(exec: &str) -> App {
        App {
            id: "t.desktop".into(),
            path: "/usr/share/applications/t.desktop".into(),
            name: "Test".into(),
            exec: exec.into(),
            icon: Some("tico".into()),
            mime: vec![],
            terminal: false,
            hidden: false,
            try_exec: None,
        }
    }

    fn s(v: &[OsString]) -> Vec<String> {
        v.iter().map(|a| a.to_string_lossy().into_owned()).collect()
    }

    fn files(f: &[&str]) -> Vec<PathBuf> {
        f.iter().map(PathBuf::from).collect()
    }

    #[test]
    fn exec_splitting_follows_the_spec() {
        assert_eq!(split_exec("a b  c"), ["a", "b", "c"]);
        assert_eq!(split_exec(r#"a "b c" d"#), ["a", "b c", "d"]);
        assert_eq!(split_exec(r#""a \"q\" \$x \\ \n""#), [r#"a "q" $x \ \n"#]);
        assert_eq!(split_exec(r#"env X="a b" prog"#), ["env", "X=a b", "prog"]);
        assert_eq!(split_exec(r#""" x"#), ["", "x"]);
        assert!(split_exec("   ").is_empty());
    }

    #[test]
    fn single_file_code_launches_once_per_file() {
        let a = app("viewer --new %f");
        let c = a.commands(&files(&["/a/1.png", "/a/2 x.png"]));
        assert_eq!(c.len(), 2);
        assert_eq!(s(&c[0]), ["viewer", "--new", "/a/1.png"]);
        assert_eq!(s(&c[1]), ["viewer", "--new", "/a/2 x.png"]);
    }

    #[test]
    fn list_code_launches_once() {
        let a = app("mpv %F");
        let c = a.commands(&files(&["/a/1.mp4", "/a/2.mp4"]));
        assert_eq!(c.len(), 1);
        assert_eq!(s(&c[0]), ["mpv", "/a/1.mp4", "/a/2.mp4"]);
    }

    #[test]
    fn url_codes_make_file_uris() {
        let a = app("browser %U");
        let c = a.commands(&files(&["/a/b c.html"]));
        assert_eq!(s(&c[0]), ["browser", "file:///a/b%20c.html"]);
        let a = app("browser --open=%u");
        let c = a.commands(&files(&["/a/x"]));
        assert_eq!(s(&c[0]), ["browser", "--open=file:///a/x"]);
    }

    #[test]
    fn no_files_drops_the_file_codes() {
        let a = app("editor %F");
        assert_eq!(s(&a.commands(&[])[0]), ["editor"]);
        let a = app("editor %f");
        assert_eq!(s(&a.commands(&[])[0]), ["editor"]);
        let a = app("editor --file=%f");
        assert_eq!(s(&a.commands(&[])[0]), ["editor", "--file="]);
    }

    #[test]
    fn other_codes() {
        let a = app("p %i %c %k 100%% %d");
        let c = a.commands(&[]);
        assert_eq!(
            s(&c[0]),
            [
                "p",
                "--icon",
                "tico",
                "Test",
                "/usr/share/applications/t.desktop",
                "100%"
            ]
        );
        let mut b = a.clone();
        b.icon = None;
        assert!(!s(&b.commands(&[])[0]).contains(&"--icon".to_string()));
    }

    #[test]
    fn non_utf8_file_names_are_passed_through() {
        use std::os::unix::ffi::OsStringExt;
        let f = PathBuf::from(OsString::from_vec(b"/a/\xff.txt".to_vec()));
        let c = app("ed %f").commands(std::slice::from_ref(&f));
        assert_eq!(c[0][1], f.as_os_str());
    }

    #[test]
    fn an_app_without_file_codes_takes_no_files() {
        let a = app("mixer");
        assert!(!a.takes_files());
        assert_eq!(s(&a.commands(&files(&["/a"]))[0]), ["mixer"]);
        assert!(app("x %U").takes_files());
    }

    const ENTRY: &str = "[Desktop Entry]\nType=Application\nName=Okular\nExec=okular %U\nIcon=okular\nMimeType=application/pdf;image/tiff;\nTerminal=false\n\n[Desktop Action x]\nName=Other\nExec=nope\n";

    #[test]
    fn parses_an_entry() {
        let a = App::parse("org.kde.okular.desktop", Path::new("/x"), ENTRY).unwrap();
        assert_eq!(a.name, "Okular");
        assert_eq!(a.mime, ["application/pdf", "image/tiff"]);
        assert!(!a.hidden && !a.terminal);
        assert!(
            App::parse(
                "l.desktop",
                Path::new("/x"),
                "[Desktop Entry]\nType=Link\nURL=x\n"
            )
            .is_none()
        );
        assert!(App::parse("n.desktop", Path::new("/x"), "[Desktop Entry]\nName=n\n").is_none());
        let h = App::parse(
            "h.desktop",
            Path::new("/x"),
            "[Desktop Entry]\nExec=h\nNoDisplay=true\n",
        )
        .unwrap();
        assert!(h.hidden);
        assert_eq!(h.name, "h");
    }

    #[test]
    fn scan_finds_ids_in_subfolders_and_earlier_dirs_win() {
        let t = tempfile::tempdir().unwrap();
        let a = t.path().join("a/applications");
        let b = t.path().join("b/applications");
        std::fs::create_dir_all(a.join("kde")).unwrap();
        std::fs::create_dir_all(&b).unwrap();
        std::fs::write(
            a.join("kde/foo.desktop"),
            "[Desktop Entry]\nExec=foo\nName=Foo A\n",
        )
        .unwrap();
        std::fs::write(a.join("x.desktop"), "[Desktop Entry]\nExec=x\nName=X from a\n").unwrap();
        std::fs::write(b.join("x.desktop"), "[Desktop Entry]\nExec=x\nName=X from b\n").unwrap();
        std::fs::write(b.join("broken.desktop"), "not a desktop file").unwrap();
        std::fs::write(b.join("readme.txt"), "x").unwrap();
        let idx = AppIndex::scan(&[t.path().join("a"), t.path().join("b"), t.path().join("missing")]);
        assert_eq!(idx.len(), 2);
        assert_eq!(idx.get("kde-foo.desktop").unwrap().name, "Foo A");
        assert_eq!(idx.get("x.desktop").unwrap().name, "X from a");
    }

    #[test]
    fn declaring_keeps_the_order_of_the_types() {
        let mk = |id: &str, m: &[&str]| App {
            id: id.into(),
            mime: m.iter().map(|s| s.to_string()).collect(),
            name: id.to_uppercase(),
            ..app("x")
        };
        let mut hidden = mk("d.desktop", &["text/x-rust"]);
        hidden.hidden = true;
        let idx = AppIndex::from_apps([
            mk("a.desktop", &["text/plain"]),
            mk("b.desktop", &["text/x-rust", "text/plain"]),
            mk("c.desktop", &["image/png"]),
            hidden,
        ]);
        let ids: Vec<_> = idx
            .declaring(&["text/x-rust".to_string(), "text/plain".to_string()])
            .iter()
            .map(|a| a.id.as_str())
            .collect();
        assert_eq!(ids, ["b.desktop", "a.desktop"]);
    }
}
