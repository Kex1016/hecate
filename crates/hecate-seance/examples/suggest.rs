//! The suggestion list over a terminal, with made-up data, in the scenes of its boards: for the headless
//! screenshots (`haiiro-iced/harness/shot.sh` drives `--list-pages` / `--page`) and for trying it.
//!
//!   cargo run -p hecate-seance --example suggest -- --page typing
//!   cargo run -p hecate-seance --example suggest -- --sizes          each page with the window it is for

use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, SystemTime};

use haiiro_iced::iced::advanced::widget::{Tree, Widget, tree};
use haiiro_iced::iced::advanced::{Clipboard, Layout, Shell, layout, renderer};
use haiiro_iced::iced::widget::{column, container, row, space, stack};
use haiiro_iced::iced::{
    self, Alignment, Element, Length, Point, Rectangle, Size, Task, Theme, mouse, padding, touch,
};
use haiiro_iced::pad::{self, keyboard::Keyboard};
use haiiro_iced::{Frame, Ink, text, tokens};
use hecate_seance::suggest::{
    Act, Arguments, Enter, Kind, Parameter, ParameterKind, Popover, Ran, Row, Signature, Suggestion, Told,
    Words, view as suggest,
};
use hecate_seance::widget::{self, Event, Input, Options, Program, Term, Zoom};

const HOME: &str = "/home/cakes";
const STRIP: f32 = 72.;

/// The pages and their windows.
const PAGES: [(&str, u32, u32); 27] = [
    ("typing", 1112, 452),
    ("chosen", 1112, 452),
    ("arguments", 1112, 232),
    ("arguments-flag", 1112, 210),
    ("arguments-program", 1112, 232),
    ("kinds", 1112, 420),
    ("kinds-files", 1112, 200),
    ("kinds-fields", 1112, 200),
    ("kinds-git", 1112, 232),
    ("history", 1112, 200),
    ("history-chosen", 1112, 200),
    ("folded", 1112, 272),
    ("folded-long", 1112, 272),
    ("folded-more", 1112, 272),
    ("placement-up", 1112, 252),
    ("placement-right", 1112, 200),
    ("placement-narrow", 520, 340),
    ("placement-tiny", 320, 316),
    ("ask", 1112, 130),
    ("ask-asking", 1112, 130),
    ("ask-answer", 1112, 210),
    ("ask-rows", 1112, 232),
    ("pointer", 1112, 272),
    ("touch", 1112, 340),
    ("text", 1360, 560),
    ("pad", 1920, 1080),
    ("pad-keys", 1920, 1080),
];

const LS: &str = "┌───┬────────────┬──────┬──────────┬─────────────┐
│ \x1b[34m#\x1b[0m │ \x1b[34mname\x1b[0m       │ \x1b[34mtype\x1b[0m │     \x1b[34msize\x1b[0m │ \x1b[34mmodified\x1b[0m    │
├───┼────────────┼──────┼──────────┼─────────────┤
│ \x1b[34m0\x1b[0m │ Cargo.lock │ file │ 214.6 kB │ \x1b[35m2 hours ago\x1b[0m │
│ \x1b[34m1\x1b[0m │ Cargo.toml │ file │   3.1 kB │ \x1b[35m2 hours ago\x1b[0m │
│ \x1b[34m2\x1b[0m │ README.md  │ file │   6.4 kB │ \x1b[35m3 weeks ago\x1b[0m │
│ \x1b[34m3\x1b[0m │ \x1b[34mcrates\x1b[0m     │ dir  │   4.0 kB │ \x1b[35m2 hours ago\x1b[0m │
│ \x1b[34m4\x1b[0m │ \x1b[34mdocs\x1b[0m       │ dir  │   4.0 kB │ \x1b[35m5 days ago\x1b[0m  │
└───┴────────────┴──────┴──────────┴─────────────┘
";

fn prompt(line: &str) -> String {
    format!(
        "\x1b]133;A\x1b\\\x1b[31m@\x1b[0m \x1b[34m~/src/hecate\x1b[0m \x1b[35mmain\x1b[0m \x1b[36m»\x1b[0m \x1b]133;B\x1b\\{line}"
    )
}

fn run(line: &str, output: &str) -> String {
    format!("{}\n\x1b]133;C\x1b\\{output}\x1b]133;D;0\x1b\\", prompt(line))
}

// ---- what is in the lists

fn words(text: &str) -> Words {
    Words::new(text, 400)
}

fn parameter(name: &str, kind: ParameterKind, short: Option<char>, shape: Option<&str>) -> Parameter {
    Parameter {
        name: words(name),
        kind,
        short,
        shape: shape.map(words),
        optional: false,
        about: Words::default(),
    }
}

/// `flags`: the long name and the short one.
fn signature(
    name: &str,
    about: &str,
    rest: Option<(&str, &str)>,
    flags: &str,
    types: &[(&str, &str)],
) -> Signature {
    let rest = rest.map(|(name, shape)| parameter(name, ParameterKind::Rest, None, Some(shape)));
    let flags = flags.split_whitespace().map(|flag| {
        let (long, short) = flag.split_once('/').expect("a short form");
        parameter(long, ParameterKind::Switch, short.chars().next(), None)
    });
    Signature {
        name: words(name),
        about: words(about),
        parameters: rest.into_iter().chain(flags).collect(),
        types: types.iter().map(|(a, b)| (words(a), words(b))).collect(),
    }
}

fn sort_by() -> Signature {
    let mut out = signature(
        "sort-by",
        "Sort by the given cell path or closure.",
        Some(("comparator", "oneof<cell-path, closure(any, any)>")),
        "reverse/r ignore-case/i natural/n custom/c",
        &[
            ("list<any>", "list<any>"),
            ("record", "record"),
            ("table", "table"),
        ],
    );
    out.parameters[1].about = words("Sort in reverse order.");
    out
}

struct Scene {
    list: Popover,
    from: usize,
}

impl Scene {
    /// A list for `line`, whose word begins at `from`.
    fn new(line: &str, from: usize) -> Scene {
        let told = Told::new(line, line.len(), format!("{HOME}/src/hecate")).expect("the end is a place");
        let list = Popover {
            list: 1,
            told,
            under: from,
            details: true,
            ..Popover::default()
        };
        Scene { list, from }
    }

    fn push(mut self, suggestion: Suggestion, lit: &[usize]) -> Scene {
        let lit = lit.iter().map(|at| *at..at + 1).collect();
        self.list.rows.push(Row { suggestion, lit });
        self
    }

    fn row(self, kind: Kind, name: &str, lit: &[usize]) -> Scene {
        let to = self.list.told.pos();
        let suggestion = Suggestion::new(name, kind, self.from..to);
        self.push(suggestion, lit)
    }

    /// Says more of the last row.
    fn with(mut self, more: impl FnOnce(Suggestion) -> Suggestion) -> Scene {
        let row = self.list.rows.last_mut().expect("a row");
        row.suggestion = more(row.suggestion.clone());
        self
    }

    fn about(self, text: &str) -> Scene {
        self.with(|row| row.about(text))
    }

    fn command(self, signature: Signature, lit: &[usize]) -> Scene {
        let (name, about) = (signature.name.to_string(), signature.about.to_string());
        self.row(Kind::Command, &name, lit).with(|mut row| {
            row.signature = Some(Box::new(signature));
            row.about(&about)
        })
    }

    fn ran(self, minutes: u64, took: f32) -> Scene {
        self.with(|mut row| {
            row.ran = Some(Box::new(Ran {
                when: now().checked_sub(Duration::from_secs(60 * minutes)),
                folder: Some(words(&format!("{HOME}/src/hecate"))),
                took: Some(Duration::from_secs_f32(took)),
                status: Some(0),
            }));
            row
        })
    }

    fn arguments(mut self, signature: Signature, at: usize) -> Scene {
        self.list.arguments = Some(Arguments {
            signature,
            at: Some(at),
        });
        self
    }

    fn chosen(mut self, row: usize) -> Scene {
        (self.list.chosen, self.list.moved) = (row, true);
        self
    }

    fn change(mut self, change: impl FnOnce(&mut Popover)) -> Scene {
        change(&mut self.list);
        self
    }
}

fn now() -> SystemTime {
    SystemTime::UNIX_EPOCH + Duration::from_secs(1_800_000_000)
}

fn so() -> Scene {
    let sort = signature(
        "sort",
        "Sort in increasing order.",
        None,
        "reverse/r ignore-case/i values/v natural/n",
        &[("list<any>", "list<any>"), ("record", "record")],
    );
    Scene::new("ls | so", 5)
        .command(sort_by(), &[0, 1])
        .command(sort, &[0, 1])
        .row(Kind::History, "sort-by modified --reverse", &[0, 1])
        .ran(20, 0.1)
        .row(Kind::History, "sort-by size | last 5", &[0, 1])
        .row(Kind::Keyword, "source", &[0, 1])
        .row(Kind::Keyword, "source-env", &[0, 1])
        .row(Kind::Command, "stor open", &[0, 5])
        .row(Kind::Command, "view source", &[5, 6])
}

fn long() -> Scene {
    let delete = signature(
        "stor delete",
        "Delete a table or specified rows in the in-memory sqlite database.",
        None,
        "table-name/t where-clause/w",
        &[("nothing", "table")],
    );
    so().row(Kind::Command, "stor create", &[0, 5])
        .command(delete, &[0, 5])
        .row(Kind::Command, "stor export", &[0, 5])
        .row(Kind::Command, "stor import", &[0, 5])
        .row(Kind::Command, "stor insert", &[0, 5])
        .row(Kind::Command, "stor reset", &[0, 5])
        .row(Kind::Command, "stor update", &[0, 5])
        .row(Kind::Program, "sops", &[0, 1])
}

fn git(line: &str, from: usize) -> Scene {
    Scene::new(line, from)
        .row(Kind::Branch, "feat/cantrip", &[5, 6])
        .about("A branch of this folder's repository.")
        .with(|row| row.fact("also on", "origin"))
        .row(Kind::Branch, "cantrip/apps", &[0, 1])
        .row(Kind::Branch, "cantrip/kit", &[0, 1])
}

fn tests() -> Scene {
    Scene::new("cargo te", 6)
        .row(Kind::Program, "test", &[0, 1])
        .about("Execute all unit and integration tests and build examples of a local package.")
        .with(|row| row.fact("from", "carapace"))
        .row(Kind::History, "test -p hecate-seance --lib", &[0, 1])
        .ran(120, 15.)
        .row(Kind::History, "test --workspace", &[0, 1])
        .row(Kind::Program, "tree", &[0])
}

fn targets(line: &str) -> Scene {
    ["all", "build", "check", "clean", "install"]
        .into_iter()
        .fold(Scene::new(line, 5), |scene, name| {
            scene.row(Kind::Target, name, &[])
        })
}

/// What stands in the terminal before the line, the line, and the list.
fn scene(page: &str) -> (String, Scene) {
    let above = run("ls", LS);
    let status = run(
        "git status --short",
        " \x1b[33mM\x1b[0m crates/hecate-seance/src/widget/grid.rs\n",
    );
    let plain = String::new();
    match page {
        "typing" => (above + &status, so()),
        "chosen" => (above + &status, so().chosen(1)),
        "arguments" => (
            plain,
            Scene::new("ls | sort-by ", 13)
                .row(Kind::History, "modified --reverse", &[])
                .ran(20, 0.1)
                .row(Kind::Flag, "--reverse", &[])
                .row(Kind::Flag, "--ignore-case", &[])
                .row(Kind::Flag, "--natural", &[])
                .row(Kind::Flag, "--custom", &[])
                .arguments(sort_by(), 0),
        ),
        "arguments-flag" => (
            plain,
            Scene::new("ls | sort-by size -", 18)
                .row(Kind::Flag, "--reverse", &[0])
                .row(Kind::Flag, "--ignore-case", &[0])
                .row(Kind::Flag, "--natural", &[0])
                .row(Kind::Flag, "--custom", &[0])
                .arguments(sort_by(), 1)
                .chosen(0),
        ),
        "arguments-program" => (
            plain,
            Scene::new("cargo test --l", 11)
                .row(Kind::Flag, "--lib", &[0, 1, 2])
                .about("Test only this package's library unit tests.")
                .with(|row| row.fact("from", "carapace, which starts nothing here"))
                .row(Kind::Flag, "--locked", &[0, 1, 2])
                .row(Kind::Flag, "--workspace", &[0, 1])
                .row(Kind::Flag, "--release", &[0, 1, 4])
                .row(Kind::Flag, "--all-features", &[0, 1, 3])
                .row(Kind::Flag, "--no-fail-fast", &[0, 1, 8]),
        ),
        "kinds" => (
            plain,
            [
                (Kind::Alias, "ll"),
                (Kind::Keyword, "let"),
                (Kind::Variable, "$nu"),
                (Kind::Module, "std"),
                (Kind::Operator, "like"),
                (Kind::Value, "light"),
                (Kind::Target, "all"),
                (Kind::Program, "less"),
            ]
            .into_iter()
            .fold(Scene::new("l", 0), |scene, (kind, name)| {
                scene.row(kind, name, &[])
            }),
        ),
        "kinds-files" => (
            plain,
            Scene::new("open c", 5)
                .row(Kind::File, "Cargo.lock", &[0])
                .row(Kind::File, "Cargo.toml", &[0])
                .with(|row| row.fact("size", "3.1 kB").fact("changed", "2 hours ago"))
                .row(Kind::Folder, "crates/", &[0])
                .row(Kind::Folder, "docs/", &[2])
                .chosen(1),
        ),
        "kinds-fields" => (
            plain,
            Scene::new("$env.xd", 5)
                .row(Kind::Field, "XDG_CURRENT_DESKTOP", &[0, 1])
                .about("string")
                .row(Kind::Field, "XDG_RUNTIME_DIR", &[0, 1])
                .row(Kind::Field, "XDG_SESSION_TYPE", &[0, 1])
                .row(Kind::Field, "XDG_DATA_DIRS", &[0, 1]),
        ),
        "kinds-git" => (
            plain,
            git("git switch ca", 11)
                .change(|list| {
                    let first = &mut list.rows[0].suggestion;
                    *first = first
                        .clone()
                        .fact("read", "from the folder's files: git was not started");
                })
                .row(Kind::Tag, "v0.9-cantrip", &[5, 6])
                .row(Kind::Remote, "cakes", &[0, 1]),
        ),
        "history" => (plain, tests()),
        "history-chosen" => (plain, tests().chosen(1)),
        "folded" => (plain, so().change(|list| list.details = false)),
        "folded-long" => (plain, long().chosen(9)),
        "folded-more" => {
            let scene = (0..200).fold(Scene::new("l", 0), |scene, n| {
                scene.row(Kind::Command, &format!("lines {n}"), &[0])
            });
            let ends = |list: &mut Popover| (list.details, list.more) = (false, true);
            (plain, scene.chosen(199).change(ends))
        }
        "placement-up" => {
            let fetched =
                "From github.com:Kex1016/hecate\n * [new branch]  cantrip/kit -> origin/cantrip/kit\n";
            (
                run("git fetch", fetched) + &"\n".repeat(9),
                git("git switch ca", 11).row(Kind::Branch, "fix/cache", &[4, 5]),
            )
        }
        "placement-right" => {
            let line = "git log --oneline --graph --decorate --since \"2 weeks ago\" --author cakes origin/main..feat/ca";
            (plain, git(line, line.len() - "feat/ca".len()))
        }
        "ask" | "ask-asking" => (
            plain,
            Scene::new("make ", 5).change(|list| {
                list.only = Some(words("make"));
                list.asking = page == "ask-asking";
            }),
        ),
        "ask-rows" => (
            plain,
            targets("make ").change(|list| list.only = Some(words("make"))),
        ),
        "ask-answer" => (
            plain,
            Scene::new("make ", 5)
                .row(Kind::Target, "all", &[])
                .with(|row| row.fact("asked", "make, just now"))
                .row(Kind::Target, "build", &[])
                .row(Kind::Target, "check", &[])
                .row(Kind::Target, "clean", &[])
                .row(Kind::Target, "install", &[]),
        ),
        "pointer" => (plain, so().chosen(1)),
        "pad" => (above, so().chosen(1)),
        "pad-keys" => (above + &status + &"\n".repeat(8), so()),
        _ => (plain, so()),
    }
}

// ---- the window

#[derive(Clone, Debug)]
enum Message {
    Term(Event),
    Input(Input),
    Act(Act),
    Scale(f32),
}

struct Demo {
    page: String,
    term: Term,
    list: Option<Arc<Popover>>,
    scale: f32,
    keys: Keyboard,
}

impl Demo {
    fn open(page: &str) -> (Demo, Task<Message>) {
        let (above, scene) = scene(page);
        let mut text = above + &prompt(scene.list.told.line());
        if matches!(page, "placement-narrow" | "placement-tiny") {
            text = text.replace("~/src/hecate\x1b[0m \x1b[35mmain", "~");
        }
        // the grey rest of the newest line that goes on like this one
        let rest = if page.starts_with("history") {
            "\x1b7\x1b[90mst -p hecate-seance --lib\x1b[0m\x1b8"
        } else {
            ""
        };
        let path = std::env::temp_dir().join(format!("seance-scene-{}", std::process::id()));
        std::fs::write(&path, (text + rest).replace('\n', "\r\n")).expect("a scene");
        let options = Options {
            program: Program::Command {
                program: "sh".into(),
                args: vec![
                    "-c".into(),
                    "stty raw -echo; cat \"$1\"; rm \"$1\"; exec cat >/dev/null".into(),
                    "sh".into(),
                    path.into(),
                ],
            },
            ..Options::default()
        };
        let (term, events) = Term::open(options).unwrap_or_else(|error| {
            eprintln!("{error}");
            std::process::exit(1);
        });
        let mut keys = Keyboard::for_terminal();
        keys.open();
        let demo = Demo {
            page: page.into(),
            term,
            list: Some(Arc::new(scene.list)),
            scale: 1.,
            keys,
        };
        let scale = iced::window::latest()
            .and_then(iced::window::scale_factor)
            .map(Message::Scale);
        (demo, Task::batch([Task::run(events, Message::Term), scale]))
    }

    fn update(&mut self, message: Message) -> Task<Message> {
        match message {
            Message::Input(Input::Key(key)) => self.term.key(key),
            Message::Input(Input::Text(text)) => self.term.text(text),
            Message::Act(act) => {
                eprintln!("{act:?}");
                if let (Act::Details, Some(list)) = (act, &mut self.list) {
                    let list = Arc::make_mut(list);
                    list.details = !list.details;
                } else {
                    self.list = None;
                }
            }
            Message::Term(Event::Exit(_)) => return iced::exit(),
            Message::Input(Input::Mouse(_)) | Message::Term(_) => {}
            Message::Scale(scale) => self.scale = scale,
        }
        Task::none()
    }

    fn view(&self) -> Element<'_, Message> {
        let by_pad = self.page.starts_with("pad");
        let typing = self.page == "pad-keys";
        let zoom = if by_pad || self.page == "text" {
            Zoom::Two
        } else {
            Zoom::One
        };
        let cursor = self.term.frame().cursor.as_ref().map(|c| (c.col, c.row));
        let (col, line) = cursor.unwrap_or_default();
        let covered = match &*self.page {
            "pad-keys" => 0.,
            "pad" => STRIP,
            _ => 0.,
        };
        let grid = widget::view(&self.term, Message::Input)
            .zoom(zoom)
            .scale(self.scale)
            .focused(true);
        // as the window does: a scene begins once its line is there
        let list = self.list.clone().filter(|_| col > 6);
        let list = suggest::view(list, Message::Act)
            .zoom(zoom)
            .cursor(col, line)
            .covered(covered)
            .pad(by_pad)
            .enter(Enter::Chosen)
            .home(Path::new(HOME))
            .now(now());
        let did = match &*self.page {
            "pointer" => Some(Hand::Pointer(Point::new(470., 120.))),
            "touch" => Some(Hand::Finger),
            _ => None,
        };
        let list = Did {
            inner: list.into(),
            did,
        };
        let over = container(stack![grid, list]).height(Length::Fill);
        if !by_pad {
            return Frame::new()
                .label("seance: ~/src/hecate")
                .padding(0)
                .width(Length::Fill)
                .height(Length::Fill)
                .push(over)
                .into();
        }
        let under: Element<'_, Message> = if typing {
            pad::keyboard::view(&self.keys, pad::Kind::One)
        } else {
            self.strip()
        };
        if typing {
            return column![over, under].into();
        }
        let under = column![space().height(Length::Fill), under];
        container(stack![over, under])
            .style(|_| container::background(tokens::Ink::Surface.color()))
            .into()
    }

    fn strip(&self) -> Element<'_, Message> {
        let say = |words: &'static str, ink: Ink| text(tokens::Role::Body, words).size(24.).ink(ink);
        let mode = container(say(suggest::MODE, Ink::Pine.on()))
            .padding([0., 14.])
            .style(|_| container::background(Ink::Pine.color()));
        let left = row![mode, say("nu", Ink::Text), say("~/src/hecate", Ink::Subtle)].spacing(24);
        let actions = self
            .list
            .as_ref()
            .map(|list| suggest::actions(list, Enter::Chosen));
        let hints = actions.map(|actions| pad::hints(&actions, pad::Kind::One));
        let line = row![left, space().width(Length::Fill)].push(hints);
        container(line.align_y(Alignment::Center))
            .padding(padding::top(18).right(40).bottom(20).left(40))
            .height(STRIP)
            .style(|_| container::background(Ink::Surface.color()))
            .into()
    }
}

/// What somebody did last, for the pictures: there is no hand where they are taken.
#[derive(Clone, Copy)]
enum Hand {
    Pointer(Point),
    Finger,
}

/// Lets its content hear it at its first frame.
struct Did<'a> {
    inner: Element<'a, Message>,
    did: Option<Hand>,
}

impl Did<'_> {
    fn cursor(&self, layout: Layout<'_>, real: mouse::Cursor) -> mouse::Cursor {
        match self.did {
            Some(Hand::Pointer(at)) => {
                let corner = layout.position();
                mouse::Cursor::Available(Point::new(corner.x + at.x, corner.y + at.y))
            }
            _ => real,
        }
    }
}

impl Widget<Message, Theme, iced::Renderer> for Did<'_> {
    fn tag(&self) -> tree::Tag {
        tree::Tag::of::<bool>()
    }

    fn state(&self) -> tree::State {
        tree::State::new(false)
    }

    fn children(&self) -> Vec<Tree> {
        vec![Tree::new(&self.inner)]
    }

    fn diff(&self, tree: &mut Tree) {
        tree.diff_children(std::slice::from_ref(&self.inner));
    }

    fn size(&self) -> Size<Length> {
        self.inner.as_widget().size()
    }

    fn layout(
        &mut self,
        tree: &mut Tree,
        renderer: &iced::Renderer,
        limits: &layout::Limits,
    ) -> layout::Node {
        self.inner
            .as_widget_mut()
            .layout(&mut tree.children[0], renderer, limits)
    }

    fn update(
        &mut self,
        tree: &mut Tree,
        event: &iced::Event,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        renderer: &iced::Renderer,
        clipboard: &mut dyn Clipboard,
        shell: &mut Shell<'_, Message>,
        viewport: &Rectangle,
    ) {
        let cursor = self.cursor(layout, cursor);
        let mut events = vec![event.clone()];
        if let Some(did) = self
            .did
            .filter(|_| !std::mem::replace(tree.state.downcast_mut(), true))
        {
            events.push(match did {
                Hand::Pointer(position) => iced::Event::Mouse(mouse::Event::CursorMoved { position }),
                Hand::Finger => iced::Event::Touch(touch::Event::FingerLifted {
                    id: touch::Finger(9),
                    position: Point::ORIGIN,
                }),
            });
        }
        for event in &events {
            let inner = self.inner.as_widget_mut();
            let state = &mut tree.children[0];
            inner.update(state, event, layout, cursor, renderer, clipboard, shell, viewport);
        }
    }

    fn mouse_interaction(
        &self,
        tree: &Tree,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        viewport: &Rectangle,
        renderer: &iced::Renderer,
    ) -> mouse::Interaction {
        let inner = self.inner.as_widget();
        inner.mouse_interaction(&tree.children[0], layout, cursor, viewport, renderer)
    }

    fn draw(
        &self,
        tree: &Tree,
        renderer: &mut iced::Renderer,
        theme: &Theme,
        style: &renderer::Style,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        viewport: &Rectangle,
    ) {
        let cursor = self.cursor(layout, cursor);
        let inner = self.inner.as_widget();
        inner.draw(
            &tree.children[0],
            renderer,
            theme,
            style,
            layout,
            cursor,
            viewport,
        );
    }
}

impl<'a> From<Did<'a>> for Element<'a, Message> {
    fn from(did: Did<'a>) -> Self {
        Element::new(did)
    }
}

fn main() -> iced::Result {
    let args: Vec<String> = std::env::args().skip(1).collect();
    for (name, wide, high) in PAGES {
        match args.first().map(String::as_str) {
            Some("--list-pages") => println!("{name}"),
            Some("--sizes") => println!("{name} {wide}x{high}"),
            _ => {}
        }
    }
    if matches!(args.first().map(String::as_str), Some("--list-pages" | "--sizes")) {
        return Ok(());
    }
    let page = args
        .iter()
        .position(|a| a == "--page")
        .and_then(|at| args.get(at + 1));
    let page = page.map_or("typing", String::as_str).to_owned();
    let size = PAGES.iter().find(|(name, ..)| *name == page);
    let (wide, high) = size.map_or((1112, 452), |(_, wide, high)| (*wide, *high));
    let boot = move || Demo::open(&page);
    let application = iced::application(boot, Demo::update, Demo::view)
        .title("seance suggestions")
        .theme(|_: &Demo| haiiro_iced::theme())
        .decorations(false)
        .window_size((wide as f32, high as f32));
    haiiro_iced::app(application).run()
}
