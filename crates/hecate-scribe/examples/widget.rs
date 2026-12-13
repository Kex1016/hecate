//! The editor widget alone, in scenes that match the Scribe boards, for trying it and for the
//! headless screenshots (`haiiro-iced/harness/shot.sh` drives `--list-pages` / `--page`).
//!
//!   cargo run -p hecate-scribe --example widget -- --page normal
//!   cargo run -p hecate-scribe --example widget -- --file some.toml [--preview]
//!
//! The status line here only shows what [`Editor::status`] reports; Scribe's real status line,
//! tabs and prompt line are the app's (E2).

use std::path::PathBuf;

use haiiro_iced::iced::widget::{Space, column, container, row, text};
use haiiro_iced::iced::{self, Background, Element, Length, Task};
use haiiro_iced::tokens::{Ink, hex, palette};
use haiiro_iced::{Frame, fonts, rich, seg};
use hecate_keys::{KeyCode, parse_sequence};
use hecate_scribe::widget::keys::APP_COMMANDS;
use hecate_scribe::widget::{Document, Editor, Event, Input, Keys, Mark, MarkKind, Mode, Query, view};

const PAGES: [&str; 7] = [
    "normal", "insert", "visual", "find", "preview", "large", "unicode",
];

const KEYMAP: &str = r#"# Satchel reads yazi's keymap format. Scribe reads [editor] from the same file.

[mgr]
prepend_keymap = [
    { on = "T", run = "shell --orphan kitty", desc = "terminal here" },
    { on = ["g", "w"], run = "cd ~/pictures/wallpapers", desc = "wallpapers" },
    { on = ["g", "c"], run = "cd /etc/cakeos", desc = "the CakeOS source" },
    { on = ["c", "d"], run = "copy dirname", desc = "copy the folder's path" },
    { on = "<C-n>", run = "shell 'dither.sh \"$@\"' --confirm", desc = "dither to haiiro" },
]

[input]
prepend_keymap = [
    { on = "<Esc>", run = "close", desc = "one Esc closes a prompt" },
]

[editor]
modal = true
wrap = false
whitespace = "trailing"
prepend_keymap = [
    { on = "<C-s>", run = "write", desc = "save" },
    { on = ["g", "l"], run = "goto-line", desc = "go to line" },
    { on = "<Space>", run = "find-next", desc = "next match" },
]

[viewer]
prepend_keymap = [
    { on = "D", run = "dither", desc = "the haiiro dither view" },
]
"#;

const CAKEOS_NIX: &str = r#"# Written by the installer. Yours to edit; update-cakeos never touches gen/.
{ lib, pkgs, ... }:
{
    cakeos.desktop = "hecate";
    cakeos.groups = [ "gaming" "creative" "development" "media" ];
    cakeos.hardware = [ "airpods" "vpn" ];
    cakeos.kernel = "cachyos";
    cakeos.primaryUser = "cakes";
    cakeos.autoLogin = false;
    cakeos.timeZone = "Europe/Budapest";
    cakeos.keyboardLayouts = [ "us" "hu" ];

    cakeos.hecate.defaultApps = {
        fileManager = "moe.haiiro.satchel.desktop";
        textEditor = "nvim.desktop";
        imageViewer = "moe.haiiro.scry.desktop";
        videoPlayer = "moe.haiiro.scry.desktop";
        mimeTypes."application/x-shellscript" = "moe.haiiro.scribe.desktop";
    };

    cakeos.affinity.enable = true;
    networking.hostName = "universe";
    boot.loader.grub.devices = [ "/dev/disk/by-id/nvme-WD_BLACK_SN850X_2TB" ];
}
"#;

const UNICODE: &str = "# Tabs, wide glyphs, marks and trailing blanks\n\
[wrap]\n\
\tindented = \"with a tab\"   \n\
kanji = \"灰色の魔女\"\n\
magyar = \"árvíztűrő tükörfúrógép\"\n\
combining = \"e\u{301} a\u{308}\"\n\
control = \"bell\u{7}here\"\n\
long = \"this line is long enough to run past the right edge of the window, so with wrap on it continues on the next row at a grapheme boundary instead of being cut off at the edge\"\n";

#[derive(Debug, Clone)]
enum Message {
    Scribe(Input),
}

struct Demo {
    editor: Editor,
    title: String,
    focused: bool,
    pane: bool,
    said: String,
}

fn editable(text: &str, name: &str) -> Editor {
    let keys = Keys::load(&[("keymap.toml", KEYMAP)], APP_COMMANDS);
    let dir = std::env::temp_dir().join("scribe-demo");
    let _ = std::fs::create_dir_all(&dir);
    let path = dir.join(name);
    let _ = std::fs::write(&path, text);
    Editor::open(&path, &keys).unwrap_or_else(|_| Editor::new(Document::from_text(text), &keys))
}

fn press(e: &mut Editor, keys: &str) {
    for k in parse_sequence(keys).unwrap() {
        let text = match k.code {
            KeyCode::Char(c) if !k.mods.ctrl => Some(c.to_string()),
            _ => None,
        };
        let _ = e.update(Input::Key { key: k, text });
    }
}

impl Demo {
    fn scene(page: &str) -> Demo {
        let mut focused = true;
        let mut pane = false;
        let (editor, title) = match page {
            "insert" => {
                let mut text = KEYMAP.to_string();
                text = text.replace(
                    "    { on = \"<Space>\", run = \"find-next\"",
                    "    { on = \"<C-f>\", run = \"find, desc = \"find\" },\n    { on = \"<Space>\", run = \"find-next\"",
                );
                let mut e = editable(&text, "keymap.toml");
                e.set_view(31, 140);
                e.goto(25, 0);
                press(&mut e, "A");
                e.set_marks(vec![Mark {
                    line: 24,
                    kind: MarkKind::Error,
                }]);
                (e, "scribe: ~/.config/hecate-satchel/keymap.toml [+]")
            }
            "visual" => {
                let mut e = editable(KEYMAP, "keymap.toml");
                e.set_view(31, 140);
                e.goto(20, 0);
                press(&mut e, "wvjje");
                (e, "scribe: ~/.config/hecate-satchel/keymap.toml")
            }
            "find" => {
                let mut e = editable(CAKEOS_NIX, "cakeos.nix");
                e.set_view(31, 140);
                e.goto(13, 0);
                e.set_find(Query {
                    pattern: r"moe\.haiiro\.(\w+)".into(),
                    regex: true,
                    ..Query::default()
                });
                e.find_accept();
                (e, "scribe: /etc/cakeos/gen/cakeos.nix")
            }
            "preview" => {
                let dir = std::env::temp_dir().join("scribe-demo");
                let _ = std::fs::create_dir_all(&dir);
                let p = dir.join("cakeos.nix");
                let _ = std::fs::write(&p, CAKEOS_NIX);
                let mut e = Editor::preview(&p).expect("preview");
                e.set_wrap(true);
                focused = false;
                pane = true;
                (e, "satchel: /etc/cakeos/gen  (preview pane, read-only)")
            }
            "large" => {
                let mut text = String::new();
                for i in 0..120_000 {
                    text.push_str(&format!(
                        "  host{i} = {{ ip = \"10.0.{}.{}\"; up = {}; }}; # entry {i}\n",
                        i / 256 % 256,
                        i % 256,
                        i % 3 == 0
                    ));
                }
                let mut e = editable(&format!("{{\n{text}}}\n"), "hosts.nix");
                press(&mut e, "G");
                (e, "scribe: ~/hosts.nix (120 002 lines, jumped to the end)")
            }
            "unicode" => {
                let keys = Keys::load(
                    &[("keymap.toml", "[editor]\nwhitespace = \"all\"\nwrap = true\n")],
                    APP_COMMANDS,
                );
                let mut e = Editor::new(Document::from_text(UNICODE), &keys);
                e.set_syntax("toml");
                e.goto(3, 9);
                (e, "scribe: unicode.toml (whitespace marks, wrap)")
            }
            _ => {
                let mut e = editable(KEYMAP, "keymap.toml");
                e.set_view(31, 140);
                e.goto(8, 4);
                (e, "scribe: ~/.config/hecate-satchel/keymap.toml")
            }
        };
        Demo {
            editor,
            title: title.into(),
            focused,
            pane,
            said: String::new(),
        }
    }

    fn file(path: PathBuf, preview: bool) -> Demo {
        let keys = Keys::load(&[], APP_COMMANDS);
        let editor = if preview {
            Editor::preview(&path)
        } else {
            Editor::open(&path, &keys)
        };
        let editor = editor.unwrap_or_else(|e| Editor::new(Document::from_text(&format!("{e}\n")), &keys));
        Demo {
            editor,
            title: format!("scribe: {}", path.display()),
            focused: true,
            pane: false,
            said: String::new(),
        }
    }

    fn update(&mut self, m: Message) -> Task<Message> {
        match m {
            Message::Scribe(input) => {
                let up = self.editor.update(input);
                for e in up.events {
                    self.said = match e {
                        Event::Command(a) => format!("app command: {a}"),
                        Event::Find { backwards } => format!("find prompt (backwards: {backwards})"),
                        Event::Refused(r) => r.to_string(),
                        Event::Changed => continue,
                    };
                }
                up.task.map(Message::Scribe)
            }
        }
    }

    fn status(&self) -> Element<'_, Message> {
        let s = self.editor.status();
        let (label, bg, fg) = match (s.mode, s.read_only.is_some()) {
            (_, true) => ("RO", Ink::Muted, Ink::Text),
            (Mode::Insert, _) => ("INS", Ink::Gold, Ink::Base),
            (Mode::Visual | Mode::VisualLine, _) => (s.mode.short(), Ink::Iris, Ink::Base),
            _ => ("NOR", Ink::Pine, Ink::Text),
        };
        let block = container(text(label).font(fonts::MONO).color(fg.color()))
            .padding([0, 8])
            .style(move |_| container::Style {
                background: Some(Background::Color(bg.color())),
                ..container::Style::default()
            });
        let mut left = vec![
            seg(format!("{}  ", s.syntax), Ink::Text),
            seg(
                format!("{} · {} · {}", s.encoding, s.line_ending, s.indent),
                Ink::Subtle,
            ),
        ];
        if s.modified {
            left.push(seg(
                format!(
                    "  [+] changed · {} since the last save",
                    s.changes_since_save.unwrap_or(0)
                ),
                Ink::Gold,
            ));
        }
        if let Some(r) = &s.read_only {
            left.push(seg(format!("  {r}"), Ink::Subtle));
        }
        let mut right = Vec::new();
        if !s.pending.is_empty() {
            right.push(seg(format!("{} …  ", s.pending), Ink::Iris));
        }
        if let Some((at, n)) = &s.find {
            right.push(seg(
                format!("{} of {n}  ", at.map_or("-".into(), |i| i.to_string())),
                Ink::Gold,
            ));
        }
        if let Some(n) = s
            .notice
            .as_ref()
            .or((!self.said.is_empty()).then_some(&self.said))
        {
            right.push(seg(format!("{n}  "), Ink::Subtle));
        }
        right.push(seg(format!("{}:{}", s.line, s.col), Ink::Text));
        row![block, rich(left), Space::new().width(Length::Fill), rich(right)]
            .spacing(16)
            .align_y(iced::Alignment::Center)
            .into()
    }

    fn view(&self) -> Element<'_, Message> {
        let editor = view(&self.editor, Message::Scribe).focused(self.focused);
        let body: Element<'_, Message> = if self.pane {
            let list = column(
                [
                    "gen/",
                    "configuration.nix",
                    "flake.lock",
                    "flake.nix",
                    "update-cakeos",
                ]
                .into_iter()
                .map(|n| text(n).font(fonts::MONO).color(Ink::Subtle.color()).into()),
            )
            .spacing(6)
            .width(Length::FillPortion(2));
            let sep = container(Space::new().width(1).height(Length::Fill)).style(|_| container::Style {
                background: Some(Background::Color(hex(palette::HIGHLIGHT_MED))),
                ..container::Style::default()
            });
            row![list, sep, container(editor).width(Length::FillPortion(3))]
                .spacing(12)
                .height(Length::Fill)
                .into()
        } else {
            editor.into()
        };
        let frame = Frame::new()
            .label(self.title.clone())
            .width(Length::Fill)
            .height(Length::Fill)
            .push(container(body).height(Length::Fill))
            .push(self.status());
        container(frame).padding([20, 16]).into()
    }
}

fn main() -> iced::Result {
    let args: Vec<String> = std::env::args().collect();
    if args.iter().any(|a| a == "--list-pages") {
        for p in PAGES {
            println!("{p}");
        }
        return Ok(());
    }
    let arg = |name: &str| {
        args.iter()
            .position(|a| a == name)
            .and_then(|i| args.get(i + 1))
            .cloned()
    };
    let page = arg("--page").unwrap_or_else(|| "normal".into());
    let file = arg("--file").map(PathBuf::from);
    let preview = args.iter().any(|a| a == "--preview");
    let boot = move || match &file {
        Some(f) => Demo::file(f.clone(), preview),
        None => Demo::scene(&page),
    };
    let application = iced::application(boot, Demo::update, Demo::view)
        .title("scribe widget")
        .theme(|_: &Demo| haiiro_iced::theme())
        .decorations(false)
        .window_size((1280., 800.));
    haiiro_iced::app(application).run()
}
