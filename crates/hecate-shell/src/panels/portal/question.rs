//! The questions Crossroads asks (contract: `crates/hecate-crossroads/src/shell.rs`), read
//! into what the dialogs draw, and the answers they give back.

use haiiro_iced::iced::advanced::image::Handle;
use serde_json::{Value, json};

fn s(v: &Value, k: &str) -> String {
    v.get(k).and_then(Value::as_str).unwrap_or_default().to_owned()
}

fn b(v: &Value, k: &str) -> bool {
    v.get(k).and_then(Value::as_bool).unwrap_or(false)
}

/// Who asks: shown as "zen" in the titles and the who-line.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct App {
    pub id: String,
    pub name: String,
    pub icon: String,
}

/// A program's own words, made safe to show in a dialog that asks for something: nothing in
/// them can break the line, turn the text around or push the rest out of the frame.
pub fn plain(words: &str) -> String {
    cut(words, 64)
}

/// [`plain`] with a limit of its own. Long words lose their middle, so both ends can be read.
pub fn cut(words: &str, max: usize) -> String {
    crate::services::updates::text::plain(words, max)
        .trim()
        .to_owned()
}

/// What to call an address, read as a browser reads it: a web address by the site it goes to, any
/// other by its kind. Nothing when it can't be read, since a guess could name the wrong site.
fn link(uri: &str) -> Option<String> {
    let url = url::Url::parse(uri).ok()?;
    match (url.scheme(), url.host_str()) {
        ("http" | "https", host) => Some(cut(host?, 64)),
        (scheme, _) => Some(format!("a {} link", cut(scheme, 24))),
    }
}

/// The app id to show under `name`, which the program chose for itself: a sandboxed app can call
/// itself "Firefox", but not take Firefox's id. Empty when there is none, or it is the name.
pub fn true_id(id: &str, name: &str) -> String {
    let id = plain(id);
    if id.to_lowercase() == name.to_lowercase() {
        String::new()
    } else {
        id
    }
}

impl App {
    fn read(q: &Value) -> App {
        let name = plain(&s(q, "app_name"));
        App {
            id: s(q, "app_id"),
            name: if name.is_empty() {
                "a program".into()
            } else {
                name.to_lowercase()
            },
            icon: s(q, "app_icon"),
        }
    }

    /// [`true_id`].
    pub fn true_id(&self) -> String {
        true_id(&self.id, &self.name)
    }
}

/// One choice of an access question: a check box (`options` empty) or a pick.
#[derive(Debug, Clone, PartialEq)]
pub struct Choice {
    pub id: String,
    pub label: String,
    pub options: Vec<(String, String)>,
    /// The value given: "true"/"false" for a check box, an option id for a pick.
    pub value: String,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Access {
    pub title: String,
    pub subtitle: String,
    pub body: String,
    pub grant: String,
    pub deny: String,
    pub choices: Vec<Choice>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct OpenApp {
    pub id: String,
    pub name: String,
    pub icon: String,
    pub comment: String,
    pub default: bool,
    pub last: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Chooser {
    pub content_type: String,
    pub filename: String,
    pub uri: String,
    /// What `uri` is called: its site, or its kind. Empty without an address.
    pub link: String,
    /// The address can't be read, so nobody can say where it goes.
    pub unsure: bool,
    pub activation_token: String,
    pub apps: Vec<OpenApp>,
    pub cursor: usize,
    pub always: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Shortcut {
    pub id: String,
    pub description: String,
    /// What the app prefers (hecate's syntax, "" none).
    pub asked: String,
    /// What it gets ("" leaves it unbound).
    pub key: String,
    /// Why `key` is taken, from Crossroads or from the dialog's own check.
    pub error: String,
    /// The person changed it here.
    pub changed: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Shortcuts {
    pub configure: bool,
    pub rows: Vec<Shortcut>,
    pub cursor: usize,
    /// Waiting for the chord of the row under the cursor.
    pub listening: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Background {
    pub comment: String,
    pub remember: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Wallpaper {
    pub path: String,
    pub name: String,
    pub set_on: String,
    /// 0 every screen, then one per output (`outputs`).
    pub place: usize,
    pub outputs: Vec<String>,
    pub dither: bool,
    /// The preview as it is, and dithered: `None` until it is read, `Some(None)` when it can't be.
    pub plain: Option<Option<Handle>>,
    pub dithered: Option<Option<Handle>>,
    /// The picture couldn't be set (the copy into the folder failed).
    pub error: String,
}

impl Wallpaper {
    /// The picture couldn't be read as it would be shown, so the desktop couldn't show it either.
    pub fn unreadable(&self) -> bool {
        self.plain == Some(None) && (!self.dither || self.dithered == Some(None))
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum Kind {
    Access(Access),
    Chooser(Chooser),
    Shortcuts(Shortcuts),
    Background(Background),
    Wallpaper(Wallpaper),
    Remote(super::remote::Remote),
    Capture(super::remote::Capture),
}

#[derive(Debug, Clone, PartialEq)]
pub struct Question {
    pub id: String,
    pub app: App,
    pub kind: Kind,
}

/// The kinds this panel draws.
pub const KINDS: &[&str] = &[
    "access",
    "app_chooser",
    "shortcuts",
    "background",
    "wallpaper",
    "remote_desktop",
    "input_capture",
];

fn apps(v: &Value) -> Vec<OpenApp> {
    v.as_array()
        .into_iter()
        .flatten()
        .filter_map(|a| {
            let id = s(a, "id");
            (!id.is_empty()).then(|| OpenApp {
                name: {
                    let n = s(a, "name");
                    cut(if n.is_empty() { &id } else { &n }, 60)
                },
                icon: s(a, "icon"),
                comment: cut(&s(a, "comment"), 120),
                default: b(a, "default"),
                last: b(a, "last"),
                id,
            })
        })
        .collect()
}

pub fn shortcut_rows(v: &Value) -> Vec<Shortcut> {
    v.as_array()
        .into_iter()
        .flatten()
        .map(|r| Shortcut {
            id: s(r, "id"),
            description: cut(&s(r, "description"), 160),
            asked: cut(&s(r, "asked"), 40),
            key: s(r, "key"),
            error: cut(&s(r, "error"), 160),
            changed: false,
        })
        .collect()
}

impl Question {
    /// Read a question; `outputs` are the screens the wallpaper dialog offers.
    pub fn read(id: &str, q: &Value, outputs: &[String]) -> Option<Question> {
        let kind = match q.get("kind")?.as_str()? {
            "access" => Kind::Access(Access {
                title: cut(&s(q, "title"), 160),
                subtitle: cut(&s(q, "subtitle"), 300),
                body: cut(&s(q, "body"), 1000),
                grant: {
                    let g = cut(&s(q, "grant_label"), 24);
                    if g.is_empty() {
                        "allow".into()
                    } else {
                        g.to_lowercase()
                    }
                },
                deny: {
                    let d = cut(&s(q, "deny_label"), 24);
                    if d.is_empty() {
                        "deny".into()
                    } else {
                        d.to_lowercase()
                    }
                },
                choices: q
                    .get("choices")
                    .and_then(Value::as_array)
                    .into_iter()
                    .flatten()
                    .map(|c| {
                        let options: Vec<(String, String)> = c
                            .get("options")
                            .and_then(Value::as_array)
                            .into_iter()
                            .flatten()
                            .map(|o| (s(o, "id"), cut(&s(o, "label"), 32)))
                            .collect();
                        let mut value = s(c, "default");
                        if options.is_empty() {
                            value = if value == "true" {
                                "true".into()
                            } else {
                                "false".into()
                            };
                        } else if !options.iter().any(|(i, _)| *i == value) {
                            value = options[0].0.clone();
                        }
                        Choice {
                            id: s(c, "id"),
                            label: cut(&s(c, "label"), 80),
                            options,
                            value,
                        }
                    })
                    .collect(),
            }),
            "app_chooser" => {
                let apps = apps(q.get("apps").unwrap_or(&Value::Null));
                let uri = s(q, "uri");
                let link = link(&uri);
                Kind::Chooser(Chooser {
                    content_type: cut(&s(q, "content_type"), 60),
                    filename: cut(&s(q, "filename"), 200),
                    unsure: !uri.is_empty() && link.is_none(),
                    link: link.unwrap_or_else(|| if uri.is_empty() { "" } else { "a link" }.into()),
                    uri: cut(&uri, 400),
                    activation_token: s(q, "activation_token"),
                    apps,
                    cursor: 0,
                    always: false,
                })
            }
            "shortcuts" => Kind::Shortcuts(Shortcuts {
                configure: b(q, "configure"),
                rows: shortcut_rows(q.get("shortcuts").unwrap_or(&Value::Null)),
                cursor: 0,
                listening: false,
            }),
            "background" => Kind::Background(Background {
                comment: cut(&s(q, "comment"), 200),
                remember: true,
            }),
            "wallpaper" => Kind::Wallpaper(Wallpaper {
                path: s(q, "path"),
                name: cut(&s(q, "name"), 120),
                set_on: s(q, "set_on"),
                place: 0,
                outputs: outputs.to_vec(),
                dither: true,
                plain: None,
                dithered: None,
                error: String::new(),
            }),
            "remote_desktop" => Kind::Remote(super::remote::Remote::read(q)),
            "input_capture" => Kind::Capture(super::remote::Capture::read(q)),
            _ => return None,
        };
        Some(Question {
            id: id.to_owned(),
            app: App::read(q),
            kind,
        })
    }

    /// `portal update`: AppChooser's `UpdateChoices` sends a new `apps` list; the cursor stays
    /// on the same app when it is still offered. True when it is not: another app is marked now.
    pub fn update(&mut self, changes: &Value) -> bool {
        if let Kind::Chooser(c) = &mut self.kind
            && let Some(list) = changes.get("apps")
        {
            let at = c.apps.get(c.cursor).map(|a| a.id.clone());
            c.apps = apps(list);
            let still = at.and_then(|id| c.apps.iter().position(|a| a.id == id));
            c.cursor = still.unwrap_or(0);
            return still.is_none();
        }
        false
    }

    /// The window's title: `access: zen asks`, `open: zine.pdf`.
    pub fn title(&self) -> String {
        match &self.kind {
            Kind::Access(_) => format!("access: {} asks", self.app.name),
            Kind::Chooser(c) => {
                let what = [&c.filename, &c.link, &c.content_type]
                    .into_iter()
                    .find(|w| !w.is_empty())
                    .map_or("", String::as_str);
                format!("open: {}", plain(what))
            }
            Kind::Shortcuts(s) if s.configure => format!("shortcuts: {}", self.app.name),
            Kind::Shortcuts(_) => format!("shortcuts: {} asks", self.app.name),
            Kind::Background(_) => format!("background: {}", self.app.name),
            Kind::Wallpaper(_) => format!("wallpaper: {} asks", self.app.name),
            Kind::Remote(_) => format!("remote: {} asks", self.app.name),
            Kind::Capture(_) => format!("input: {} asks", self.app.name),
        }
    }
}

/// The answers, one per kind. `yes` is the gold button (y, or Enter where the dialog says so),
/// otherwise the person said no (n) or closed it (Esc).
pub fn access_answer(a: &Access, yes: bool) -> Value {
    if !yes {
        return json!({ "response": 1 });
    }
    json!({
        "response": 0,
        "choices": a.choices.iter().map(|c| json!([c.id, c.value])).collect::<Vec<_>>(),
    })
}

pub fn chooser_answer(c: &Chooser, yes: bool) -> Value {
    match c.apps.get(c.cursor).filter(|_| yes) {
        Some(app) => json!({
            "response": 0,
            "choice": app.id,
            "always": c.always,
            "activation_token": c.activation_token,
        }),
        None => json!({ "response": 1 }),
    }
}

pub fn shortcuts_answer(s: &Shortcuts, yes: bool) -> Value {
    if !yes {
        return json!({ "response": 1 });
    }
    json!({
        "response": 0,
        "shortcuts": s.rows.iter().map(|r| json!({ "id": r.id, "key": r.key })).collect::<Vec<_>>(),
    })
}

/// `Esc`: the person didn't decide (Crossroads lets it run this time only).
pub fn background_answer(bg: &Background, allow: Option<bool>) -> Value {
    match allow {
        Some(allow) => json!({ "response": 0, "allow": allow, "remember": bg.remember }),
        None => json!({ "response": 1 }),
    }
}

pub fn wallpaper_answer(w: &Wallpaper, yes: bool) -> Value {
    if !yes {
        return json!({ "response": 1 });
    }
    let place = match w.place {
        0 => "all".to_owned(),
        n => w.outputs.get(n - 1).cloned().unwrap_or_else(|| "all".into()),
    };
    json!({ "response": 0, "where": place, "dither": w.dither })
}

impl Shortcuts {
    /// How many get a key.
    pub fn bound(&self) -> usize {
        self.rows.iter().filter(|r| !r.key.is_empty()).count()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_every_kind() {
        let q = Question::read(
            "/r/1",
            &json!({"kind": "access", "app_id": "", "app_name": "", "title": "Use the camera?",
                "choices": [{"id": "c", "label": "cam", "options": [], "default": "true"},
                            {"id": "p", "label": "pick", "options": [{"id": "a", "label": "A"}, {"id": "b", "label": "B"}], "default": "zz"}]}),
            &[],
        )
        .unwrap();
        assert_eq!(q.app.name, "a program");
        assert_eq!(q.title(), "access: a program asks");
        let Kind::Access(a) = &q.kind else { panic!() };
        assert_eq!(a.grant, "allow");
        assert_eq!(
            a.choices[1].value, "a",
            "an unknown default falls to the first option"
        );
        assert_eq!(
            access_answer(a, true),
            json!({"response": 0, "choices": [["c", "true"], ["p", "a"]]})
        );
        assert_eq!(access_answer(a, false), json!({"response": 1}));

        let mut q = Question::read(
            "/r/2",
            &json!({"kind": "app_chooser", "app_name": "Discord", "filename": "zine.pdf", "activation_token": "t",
                "apps": [{"id": "org.kde.okular", "name": "Okular", "default": true}, {"id": "scry", "name": "Scry", "last": true}]}),
            &[],
        )
        .unwrap();
        assert_eq!(q.title(), "open: zine.pdf");
        if let Kind::Chooser(c) = &mut q.kind {
            c.cursor = 1;
        }
        q.update(&json!({"apps": [{"id": "zen"}, {"id": "scry"}]}));
        let Kind::Chooser(c) = &q.kind else { panic!() };
        assert_eq!(c.cursor, 1, "the cursor follows its app");
        assert_eq!(c.apps[0].name, "zen");
        assert_eq!(
            chooser_answer(c, true),
            json!({"response": 0, "choice": "scry", "always": false, "activation_token": "t"})
        );

        let q = Question::read(
            "/r/3",
            &json!({"kind": "shortcuts", "app_name": "Vesktop", "shortcuts": [
                {"id": "ptt", "description": "push to talk", "asked": "Ctrl+grave", "key": "Ctrl+grave", "error": ""},
                {"id": "call", "description": "answer", "asked": "", "key": "", "error": ""}]}),
            &[],
        )
        .unwrap();
        let Kind::Shortcuts(s) = &q.kind else { panic!() };
        assert_eq!(s.bound(), 1);
        assert_eq!(
            shortcuts_answer(s, true),
            json!({"response": 0, "shortcuts": [{"id": "ptt", "key": "Ctrl+grave"}, {"id": "call", "key": ""}]})
        );

        let q = Question::read("/r/4", &json!({"kind": "background", "app_name": "Discord"}), &[]).unwrap();
        let Kind::Background(bg) = &q.kind else { panic!() };
        assert_eq!(
            background_answer(bg, Some(true)),
            json!({"response": 0, "allow": true, "remember": true})
        );
        assert_eq!(background_answer(bg, None), json!({"response": 1}));

        let q = Question::read(
            "/r/5",
            &json!({"kind": "wallpaper", "path": "/p/a.jpg", "name": "a.jpg", "set_on": "background"}),
            &["DP-1".into()],
        )
        .unwrap();
        let Kind::Wallpaper(mut w) = q.kind else { panic!() };
        assert_eq!(
            wallpaper_answer(&w, true),
            json!({"response": 0, "where": "all", "dither": true})
        );
        w.place = 1;
        w.dither = false;
        assert_eq!(
            wallpaper_answer(&w, true),
            json!({"response": 0, "where": "DP-1", "dither": false})
        );

        assert!(Question::read("/r/6", &json!({"kind": "screencast"}), &[]).is_none());
    }
}
