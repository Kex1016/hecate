//! The terminal alone: for trying it, and in scenes that match the Seance boards for the headless
//! screenshots (`haiiro-iced/harness/shot.sh` drives `--list-pages` / `--page`).
//!
//!   cargo run -p hecate-seance --example widget                      your shell
//!   cargo run -p hecate-seance --example widget -- -e btop           a program
//!   cargo run -p hecate-seance --example widget -- --page text

use std::fmt::Write as _;

use haiiro_iced::iced::widget::container;
use haiiro_iced::iced::{self, Element, Length, Task};
use haiiro_iced::{Frame, tokens};
use hecate_seance::vt::terminal::ScrollViewport;
use hecate_seance::widget::{
    self, Core, Event, Guest, Input, MouseAct, Options, Over, Paint, Program, Term, Zoom,
};

const PAGES: [&str; 8] = [
    "text", "shell", "lines", "large", "larger", "states", "bar", "picture",
];

#[derive(Clone, Debug)]
enum Message {
    Term(Event),
    Input(Input),
    Scale(f32),
}

struct Demo {
    term: Term,
    title: String,
    zoom: Zoom,
    scale: f32,
    focused: bool,
}

/// Marks what a search would, on the page that shows it.
struct Found;

impl Guest for Found {
    fn paint(&mut self, _: &mut Core, paint: &mut Paint) {
        let top = paint.rows().start;
        paint.over(
            top + 2,
            2..8,
            Over::Block {
                back: tokens::palette::GOLD,
                ink: tokens::palette::SURFACE,
            },
        );
        paint.row_back(top + 5, tokens::palette::OVERLAY);
        paint.dim(top + 7..top + 10);
        paint.over(
            top + 11,
            4..6,
            Over::Text {
                text: "ab".into(),
                back: tokens::palette::IRIS,
                ink: tokens::palette::SURFACE,
            },
        );
    }
}

fn prompt(folder: &str, command: &str) -> String {
    format!(
        "\x1b]133;A\x1b\\\x1b[31m@\x1b[0m \x1b[34m{folder}\x1b[0m \x1b[36m»\x1b[0m \x1b]133;B\x1b\\{command}"
    )
}

fn run(folder: &str, command: &str, output: &str, code: i32) -> String {
    format!(
        "{}\r\n\x1b]133;C\x1b\\{output}\x1b]133;D;{code}\x1b\\",
        prompt(folder, command)
    )
}

fn text() -> String {
    let mut out = String::from(
        "\r\n\x1b[2mstyles a program can ask for\x1b[0m\r\n  plain   \x1b[1mbold\x1b[0m   \x1b[2mfaint\x1b[0m   \x1b[3mitalic\x1b[0m   \x1b[4munderline\x1b[0m   \x1b[4:3;58;2;235;111;146mcurly\x1b[0m   \x1b[9mstruck\x1b[0m   \x1b[7m inverse \x1b[0m   \x1b]8;;https://example.org\x1b\\a link\x1b]8;;\x1b\\\r\n  \x1b[21mdouble\x1b[0m   \x1b[4:4mdotted\x1b[0m   \x1b[4:5mdashed\x1b[0m   \x1b[53mover\x1b[0m   \x1b[1;31mbold red\x1b[0m   \x1b[1;7m bold inverse \x1b[0m   \x1b[3;32mitalic pine\x1b[0m\r\n\r\n\x1b[2mthe 16 colours, by number\x1b[0m\r\n  ",
    );
    for n in 0..8 {
        let _ = write!(out, "\x1b[4{n}m    ");
    }
    out.push_str("\x1b[0m\r\n  ");
    for n in 0..8 {
        let _ = write!(out, "\x1b[10{n}m    ");
    }
    out.push_str("\x1b[0m\r\n\r\n  ");
    for n in 0..64 {
        let at = f64::from(n) / 63.;
        let mix = |a: f64, b: f64| (a + (b - a) * at) as u8;
        let _ = write!(
            out,
            "\x1b[48;2;{};{};{}m ",
            mix(235., 49.),
            mix(111., 116.),
            mix(146., 143.)
        );
    }
    out.push_str("\x1b[0m\r\n  ");
    for n in 0..64 {
        let _ = write!(out, "\x1b[38;5;{}m█", 16 + n * 3);
    }
    out.push_str("\x1b[0m\r\n\r\n\x1b[2mlines and blocks always meet\x1b[0m\r\n  ┌──────────┬──────────┐  ╔══════════╗  ░░▒▒▓▓██  ▚▚▚▚\r\n  │ cpu  41% │ mem  62% │  ║  haiiro  ║  ██▓▓▒▒░░  ▌▐▌▐\r\n  └──────────┴──────────┘  ╚══════════╝\r\n\r\n\x1b[2ma glyph the face lacks comes from Unifont and keeps its cells\x1b[0m\r\n  日本語のテキスト¦  한국어  中文  λ → ✓ € ő ű e\u{301} 👻 ❯ ✔ ➜ x\r\n  0123456789abcdef¦  eight wide glyphs fill sixteen cells\r\n\r\n");
    out + &prompt("~", "echo ")
}

fn lines() -> String {
    let mut out = String::new();
    for (from, to) in [
        (0x2500, 0x2580),
        (0x2580, 0x25a0),
        (0x2800, 0x2840),
        (0xe0b0, 0xe0b4),
        (0x1fb00, 0x1fb3c),
    ] {
        for (n, c) in (from..to).filter_map(char::from_u32).enumerate() {
            let _ = write!(out, "{c} ");
            if n % 32 == 31 {
                out.push_str("\r\n\r\n");
            }
        }
        out.push_str("\r\n\r\n");
    }
    out + "┏━━┳━━┓ ╭──┬──╮ ╒══╤══╕ ╓──╥──╖ ┍━━┯━━┑\r\n┃  ┃  ┃ │  │  │ │  │  │ ║  ║  ║ │  │  │\r\n┣━━╋━━┫ ├──┼──┤ ╞══╪══╡ ╟──╫──╢ ┝━━┿━━┥ ┄┄┄ ┅┅┅ ┈┈┈ ┉┉┉ ╌╌╌ ╍╍╍\r\n┃  ┃  ┃ │  │  │ │  │  │ ║  ║  ║ │  │  │ ┆┇┊┋╎╏ ╱╲╳\r\n┗━━┻━━┛ ╰──┴──╯ ╘══╧══╛ ╙──╨──╜ ┕━━┷━━┙ ┆┇┊┋╎╏ ╲╱╳\r\n"
}

fn shell() -> String {
    run(
        "~/src/hecate",
        "cargo build -p hecate-shell",
        "   \x1b[1;32mCompiling\x1b[0m hecate-shell v0.9.0\r\n    \x1b[1;32mFinished\x1b[0m in 41.20s\r\n",
        0,
    ) + &run(
        "~/src/hecate",
        "cargo test -p hecate-keys",
        "test sequence::two_keys ... \x1b[31mFAILED\x1b[0m\r\n\x1b[1;31merror\x1b[0m: test failed\r\n",
        101,
    ) + &run(
        "~/src/hecate",
        "git status --short",
        " \x1b[31mM\x1b[0m crates/hecate-seance/Cargo.toml\r\n\x1b[31m??\x1b[0m docs/seance.md\r\n",
        0,
    ) + &prompt(
        "~/src/hecate",
        "nix flake check\r\n\x1b]133;C\x1b\\evaluating...\r\n",
    )
}

/// A dark gradient with a disc, sent as plain pixels, and one over the limit.
fn picture() -> String {
    let (w, h) = (160usize, 96usize);
    let mut pixels = Vec::with_capacity(w * h * 3);
    for y in 0..h {
        for x in 0..w {
            let far = (x as f32 - 110.).hypot(y as f32 - 34.);
            let c = if far < 18. {
                [224, 222, 244]
            } else {
                [38 + (y / 4) as u8, 35, 58 + (x / 4) as u8]
            };
            pixels.extend_from_slice(&c);
        }
    }
    let mut out = String::from("above the picture\r\n");
    let encoded = base64(&pixels);
    let pieces: Vec<&str> = encoded
        .as_bytes()
        .chunks(4096)
        .map(|c| std::str::from_utf8(c).unwrap())
        .collect();
    for (n, piece) in pieces.iter().enumerate() {
        let more = u8::from(n + 1 < pieces.len());
        let head = if n == 0 {
            "a=T,f=24,s=160,v=96,i=5,c=40,r=12,"
        } else {
            ""
        };
        let _ = write!(out, "\x1b_G{head}m={more};{piece}\x1b\\");
    }
    out.push_str("\r\nbelow it\r\n");
    let header = [
        &b"\x89PNG\r\n\x1a\n\0\0\0\x0dIHDR"[..],
        &9200u32.to_be_bytes(),
        &6100u32.to_be_bytes(),
        &[8, 6, 0, 0, 0, 0, 0, 0, 0],
    ]
    .concat();
    let _ = write!(
        out,
        "\x1b_Ga=T,f=100,i=6,c=40,r=6;{}\x1b\\\r\nand after both",
        base64(&header)
    );
    out
}

fn base64(bytes: &[u8]) -> String {
    const DIGITS: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    bytes
        .chunks(3)
        .flat_map(|t| {
            let at = |n: usize| u32::from(t.get(n).copied().unwrap_or(0));
            let all = at(0) << 16 | at(1) << 8 | at(2);
            (0..4).map(move |n| {
                if n <= t.len() {
                    char::from(DIGITS[(all >> (18 - 6 * n) & 63) as usize])
                } else {
                    '='
                }
            })
        })
        .collect()
}

impl Demo {
    fn open(page: Option<&str>, command: &[String]) -> (Demo, Task<Message>) {
        let mut options = Options::default();
        let mut demo = (Zoom::One, true);
        let scene = page.map(|page| match page {
            "text" => text(),
            "lines" => lines(),
            "large" => {
                demo.0 = Zoom::Two;
                shell()
            }
            "larger" => {
                demo.0 = Zoom::Three;
                shell()
            }
            "states" => {
                demo.1 = false;
                options.guest = Some(Box::new(|| Box::new(Found)));
                shell() + &shell()
            }
            "bar" => shell() + "\x1b[6 q",
            "picture" => picture(),
            _ => shell() + &prompt("~/src/hecate", ""),
        });
        if let Some(scene) = scene {
            // it has to be longer than a program's argument may be, so it goes through a file
            let path = std::env::temp_dir().join(format!("seance-scene-{}", std::process::id()));
            std::fs::write(&path, scene).expect("a scene");
            options.program = Program::Command {
                program: "sh".into(),
                args: vec![
                    "-c".into(),
                    "stty raw -echo; cat \"$1\"; rm \"$1\"; exec cat >/dev/null".into(),
                    "sh".into(),
                    path.into(),
                ],
            };
        } else if let Some((program, args)) = command.split_first() {
            options.program = Program::Command {
                program: program.into(),
                args: args.iter().map(Into::into).collect(),
            };
        }
        let (term, events) = Term::open(options).unwrap_or_else(|error| {
            eprintln!("{error}");
            std::process::exit(1);
        });
        let demo = Demo {
            term,
            title: "seance".into(),
            zoom: demo.0,
            scale: 1.,
            focused: demo.1,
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
            Message::Input(Input::Mouse(mouse)) => {
                if let MouseAct::Wheel { rows, .. } = mouse.act {
                    self.term
                        .with(move |core| core.scroll(ScrollViewport::Delta(rows as isize)));
                }
            }
            Message::Term(Event::Title(title)) => self.title = format!("seance: {title}"),
            Message::Term(Event::Exit(_)) => return iced::exit(),
            Message::Term(_) => {}
            Message::Scale(scale) => self.scale = scale,
        }
        Task::none()
    }

    fn view(&self) -> Element<'_, Message> {
        let grid = widget::view(&self.term, Message::Input)
            .zoom(self.zoom)
            .scale(self.scale)
            .focused(self.focused);
        let frame = Frame::new()
            .label(self.title.clone())
            .width(Length::Fill)
            .height(Length::Fill)
            .push(container(grid).height(Length::Fill));
        container(frame).padding([20, 16]).into()
    }
}

fn main() -> iced::Result {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.iter().any(|a| a == "--list-pages") {
        println!("{}", PAGES.join("\n"));
        return Ok(());
    }
    let after = |name: &str| {
        args.iter()
            .position(|a| a == name)
            .map(|i| args[i + 1..].to_vec())
    };
    let page = after("--page").and_then(|rest| rest.first().cloned());
    let command = after("-e").unwrap_or_default();
    let boot = move || Demo::open(page.as_deref(), &command);
    let application = iced::application(boot, Demo::update, Demo::view)
        .title("seance widget")
        .theme(|_: &Demo| haiiro_iced::theme())
        .decorations(false)
        .window_size((1280., 800.));
    haiiro_iced::app(application).run()
}
