//! `claudeAsk`: ask Claude (Mod+/, the `claudeAskToggle` shortcut; the launcher's `?`; the
//! region tools' ask). A 640px window at the top right of the focused output, next to the window
//! it asks about rather than over it. The context it may send is taken when it opens and shown
//! as chips; only the chips that are on go with the question, and the footer says which.
//!
//! What it runs on is `services/claude/ask.rs`: the user's own `claude -p` with no tools, no MCP
//! servers, no hooks and no CLAUDE.md. A command in an answer runs only from the gold button
//! (or ctrl enter).

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use haiiro_iced::held::moves;
use haiiro_iced::iced;
use haiiro_iced::shell::code_block;
use haiiro_iced::text::{Seg, seg};
use haiiro_iced::tokens::{BAR_HEIGHT, PANEL_WIDTH};
use haiiro_iced::{Frame, Ink, InkButton, Pixelate, Role, TextInput, Toggle, caption, hint, hr, rich, text};
use iced::keyboard::{self, Key, Modifiers, key::Named, key::Physical};
use iced::widget::{Column, Row, Space, container, mouse_area, opaque, row, stack};
use iced::{Alignment, Element, Length, Subscription, Task, event};

use crate::core::arm::Held;
use crate::core::panel::{Answer, Ctx, Event, Panel};
use crate::core::surfaces::{KeyboardInteractivity, Layer, On, Surface, SurfaceKey};
use crate::ipc::Checked;
use crate::panels::common;
use crate::services::claude::ask::{self, Ask, Phase, Question};
use crate::services::claude::parse::{self, Block, Chip, Code, Piece, Sent};
use crate::services::{self, Handle};

pub const FIELD: &str = "claude-ask-field";
pub const ANSWER: &str = "claude-ask-answer";
/// The window is 50px under the bar and 60px from the right edge.
const TOP: f32 = 50.;
const RIGHT: f32 = 60.;
/// The launcher closes and gives keyboard focus back first.
const LAUNCHER_DELAY_MS: u64 = 120;

/// What the panel saw when it opened. Only what a chip lets through is sent.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Capture {
    pub selection: String,
    pub clipboard: String,
    pub clipboard_image: Option<PathBuf>,
    pub screenshot: Option<PathBuf>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Kind {
    /// Mod+/: about what is in front of you.
    Desktop,
    /// The launcher's `?`: a question with no context at all.
    Bare,
    /// The region tools: a PNG of a region (its path and size).
    Region(PathBuf, u32, u32),
}

impl Kind {
    fn word(&self) -> &'static str {
        match self {
            Kind::Desktop => "desktop",
            Kind::Bare => "none",
            Kind::Region(..) => "region",
        }
    }
}

#[derive(Debug, Clone)]
pub enum Message {
    Ask(Arc<ask::State>),
    Captured(Box<Capture>),
    Input(String),
    Run,
    Copy,
    Stop,
    Continue,
    Chip(&'static str),
    Choose(usize),
    /// A key went down: key, modifiers, captured, physical key, repeat.
    Key(Key, Modifiers, bool, Physical, bool),
    /// A key went up.
    KeyUp(Physical),
    Launcher(String),
    Close,
    Closed,
    Dots,
    Done,
}

#[derive(Default)]
pub struct ClaudeAsk {
    open: bool,
    mapped: bool,
    state: Arc<ask::State>,
    blocks: Vec<Block>,
    capturing: bool,
    kind: Option<Kind>,
    /// (app id, title) of the window that had focus when it opened.
    window: Option<(String, String)>,
    capture: Capture,
    chips: Vec<Chip>,
    pending_question: String,
    prompt: String,
    /// After an answer: the first key typed starts a new question.
    replace_on_type: bool,
    /// A held Enter asks or runs once.
    held: Held,
    /// [`moves`] at the last key: a hold ends when the keyboard goes elsewhere.
    moved: u64,
    command_index: usize,
    sent_summary: String,
    last_question: String,
    dots: usize,
    /// The terminal commands run in, from the focused window's app id.
    terminal: String,
    enabled: bool,
}

/// The chips, in board order: region, window, selection, screenshot, clipboard.
pub fn chips(kind: &Kind, window: &Option<(String, String)>, c: &Capture) -> Vec<Chip> {
    let desktop = *kind == Kind::Desktop;
    let mut out = Vec::new();
    if let Kind::Region(_, w, h) = kind {
        let mut chip = Chip::new("region", format!("region · {w}×{h}"), true);
        chip.width = *w;
        chip.height = *h;
        out.push(chip);
    }
    if let Some((app, title)) = window {
        let title = if title.chars().count() > 36 {
            format!("{}…", title.chars().take(35).collect::<String>())
        } else {
            title.clone()
        };
        let label = format!(
            "window: {app}{}",
            if title.is_empty() {
                String::new()
            } else {
                format!(" {title}")
            }
        );
        out.push(Chip::new("window", label.trim(), desktop));
    }
    if !c.selection.is_empty() {
        let n = parse::line_count(&c.selection);
        let mut chip = Chip::new(
            "selection",
            format!("selection · {n} {}", if n == 1 { "line" } else { "lines" }),
            desktop,
        );
        chip.lines = n;
        out.push(chip);
    }
    if c.screenshot.is_some() {
        let mut chip = Chip::new("screenshot", "screenshot", false);
        chip.image = true;
        out.push(chip);
    }
    if c.clipboard_image.is_some() {
        let mut chip = Chip::new("clipboard", "clipboard · image", false);
        chip.image = true;
        out.push(chip);
    } else if !c.clipboard.is_empty() {
        let mut chip = Chip::new("clipboard", "clipboard", false);
        chip.lines = parse::line_count(&c.clipboard);
        out.push(chip);
    }
    out
}

/// The terminal a command runs in: the focused window's when it is one, else the configured one.
pub fn terminal_command(configured: &str, app_id: &str) -> String {
    let app = app_id.to_lowercase();
    if app.is_empty() {
        return configured.to_owned();
    }
    let first = configured.split_whitespace().next().unwrap_or("");
    if first.rsplit('/').next() == Some(app.as_str()) {
        return configured.to_owned();
    }
    let known = match app.as_str() {
        "kitty" => "kitty",
        "foot" => "foot",
        "footclient" => "footclient",
        "alacritty" => "alacritty",
        "ghostty" | "com.mitchellh.ghostty" => "ghostty",
        "konsole" | "org.kde.konsole" => "konsole",
        "xterm" => "xterm",
        _ => return configured.to_owned(),
    };
    known.to_owned()
}

/// `bash -c <script>` for a command to run in a terminal: the window's directory, else home.
pub fn run_script(dir: &str, home: &str, script: &str) -> String {
    let dir = match dir.strip_prefix('~') {
        Some(rest) if rest.is_empty() || rest.starts_with('/') => format!("{home}{rest}"),
        _ => dir.to_owned(),
    };
    let cd = if dir.is_empty() {
        "cd; ".to_owned()
    } else {
        format!(
            "cd {} 2>/dev/null || cd; ",
            crate::panels::region::actions::q(&dir)
        )
    };
    format!("{cd}{script}\nprintf '\\n'; exec \"${{SHELL:-bash}}\"")
}

impl ClaudeAsk {
    fn busy(&self) -> bool {
        self.state.phase.busy()
    }

    fn commands(&self) -> Vec<&Code> {
        self.blocks
            .iter()
            .filter_map(|b| match b {
                Block::Code(c) if c.runnable => Some(c),
                _ => None,
            })
            .collect()
    }

    fn command(&self) -> Option<&Code> {
        let cmds = self.commands();
        cmds.get(self.command_index.min(cmds.len().saturating_sub(1)))
            .copied()
    }

    fn chips_on(&self) -> Vec<&Chip> {
        self.chips.iter().filter(|c| c.on).collect()
    }

    fn pending_summary(&self) -> String {
        parse::summary(&self.chips_on())
    }

    fn toggle(&mut self, ctx: &Ctx) -> Task<Message> {
        if !ctx.config.claude.enable && !self.open {
            return Task::none();
        }
        if self.open || self.capturing {
            self.close()
        } else {
            self.open_with(Kind::Desktop, String::new(), ctx)
        }
    }

    fn open_with(&mut self, kind: Kind, question: String, ctx: &Ctx) -> Task<Message> {
        if !ctx.config.claude.enable {
            return Task::none();
        }
        let handle = Handle::<Ask>::get();
        handle.send(ask::Command::Reset);
        handle.send(ask::Command::Find);
        self.prompt.clear();
        self.last_question.clear();
        self.sent_summary.clear();
        self.command_index = 0;
        self.replace_on_type = false;
        self.pending_question = question.trim().to_owned();
        self.window = match kind {
            Kind::Bare => None,
            _ => ctx.compositor.focused_window().map(|w| {
                (
                    w.app_id.clone().unwrap_or_default(),
                    w.title.clone().unwrap_or_default(),
                )
            }),
        };
        self.terminal = terminal_command(
            &ctx.config.apps.terminal,
            self.window.as_ref().map(|w| w.0.as_str()).unwrap_or(""),
        );
        self.capture = Capture::default();
        self.chips.clear();
        self.capturing = true;
        let output = match kind {
            Kind::Desktop => ctx.compositor.focused_output.clone().unwrap_or_default(),
            _ => String::new(),
        };
        let word = kind.word();
        self.kind = Some(kind);
        Task::perform(capture(output, word), |c| Message::Captured(Box::new(c)))
    }

    fn captured(&mut self, c: Capture, ctx: &Ctx) -> Task<Message> {
        if !self.capturing {
            return Task::none();
        }
        self.capturing = false;
        let kind = self.kind.clone().unwrap_or(Kind::Desktop);
        self.capture = c;
        self.chips = chips(&kind, &self.window, &self.capture);
        self.open = true;
        self.mapped = true;
        let mut tasks = vec![common::focus(FIELD)];
        if !self.pending_question.is_empty() {
            let q = std::mem::take(&mut self.pending_question);
            tasks.push(self.ask(&q, ctx));
        }
        Task::batch(tasks)
    }

    fn close(&mut self) -> Task<Message> {
        self.capturing = false;
        if self.open || self.mapped {
            Handle::<Ask>::get().send(ask::Command::Stop);
        }
        self.open = false;
        // screenshots and copies of the clipboard live only while the panel is up
        let dir = ask::run_dir();
        std::thread::spawn(move || {
            let _ = std::fs::remove_dir_all(dir);
        });
        Task::none()
    }

    /// Send the question with what the chips that are on let through.
    fn ask(&mut self, text: &str, ctx: &Ctx) -> Task<Message> {
        if !ctx.config.claude.enable || !self.state.available || self.busy() {
            return Task::none();
        }
        let q = text.trim().to_owned();
        let on: Vec<Chip> = self.chips_on().into_iter().cloned().collect();
        if q.is_empty() && on.is_empty() {
            return Task::none();
        }
        let mut sent = Sent::default();
        let mut images = Vec::new();
        for chip in &on {
            match chip.id {
                "window" => sent.window = self.window.clone(),
                "selection" => sent.selection = Some(self.capture.selection.clone()),
                "clipboard" => match &self.capture.clipboard_image {
                    Some(p) => {
                        sent.clipboard_image = true;
                        images.push(p.clone());
                    }
                    None => sent.clipboard = Some(self.capture.clipboard.clone()),
                },
                "screenshot" => {
                    sent.screenshot = true;
                    images.extend(self.capture.screenshot.clone());
                }
                "region" => {
                    if let Some(Kind::Region(path, w, h)) = &self.kind {
                        sent.region = Some((*w, *h));
                        images.push(path.clone());
                    }
                }
                _ => {}
            }
        }
        self.sent_summary = parse::summary(&on.iter().collect::<Vec<_>>());
        self.command_index = 0;
        self.blocks.clear();
        Handle::<Ask>::get().send(ask::Command::Ask(Question {
            text: q,
            sent,
            images,
        }));
        Task::none()
    }

    fn run_command(&mut self, ctx: &Ctx) -> Task<Message> {
        let Some(code) = self.command().filter(|c| !c.open).cloned() else {
            return Task::none();
        };
        if self.state.phase != Phase::Done {
            return Task::none();
        }
        let dir = parse::path_from_title(self.window.as_ref().map(|w| w.1.as_str()).unwrap_or(""));
        let home = std::env::var("HOME").unwrap_or_default();
        let inner = run_script(&dir, &home, &code.script());
        super::bash(&format!("{} -e bash -c \"$1\"", self.terminal), &[&inner], None);
        let _ = ctx;
        self.close()
    }

    fn continue_in_claude_code(&mut self) -> Task<Message> {
        if self.state.session_id.is_empty() || !self.state.available {
            return Task::none();
        }
        let q = crate::panels::region::actions::q;
        let inner = format!(
            "cd {} && {} --resume {}; exec \"${{SHELL:-bash}}\"",
            q(&ask::ask_dir().display().to_string()),
            q(&self.state.claude_path),
            q(&self.state.session_id)
        );
        super::bash(&format!("{} -e bash -c \"$1\"", self.terminal), &[&inner], None);
        self.close()
    }

    fn select_command(&mut self, delta: isize) {
        let n = self.commands().len() as isize;
        if n > 0 {
            self.command_index = ((self.command_index as isize + delta).rem_euclid(n)) as usize;
        }
    }

    fn on_state(&mut self, state: Arc<ask::State>) -> Task<Message> {
        let before = self.state.phase;
        self.blocks = parse::blocks(&state.answer);
        self.state = state.clone();
        let mut tasks = Vec::new();
        // a question asked from elsewhere (the launcher) shows on the line
        if !state.question.is_empty() && state.question != self.last_question {
            self.last_question = state.question.clone();
            if self.prompt != state.question {
                self.prompt = state.question.clone();
            }
        }
        if before != state.phase && matches!(state.phase, Phase::Done | Phase::Error) && self.open {
            // a finished answer: typing starts a follow-up in place of the question
            self.replace_on_type = true;
            tasks.push(common::focus(FIELD));
        }
        if state.phase.busy() {
            tasks.push(iced::widget::operation::snap_to_end(iced::widget::Id::new(
                ANSWER,
            )));
        }
        Task::batch(tasks)
    }

    fn input(&mut self, new: String) {
        if self.replace_on_type {
            self.replace_on_type = false;
            // the first thing typed after an answer replaces the old question
            if new.len() > self.prompt.len() && new.starts_with(&self.prompt) {
                self.prompt = new[self.prompt.len()..].to_owned();
                return;
            }
        }
        self.prompt = new;
    }

    /// `fresh`: pressed anew, not the repeat of a held key.
    fn key(&mut self, key: Key, mods: Modifiers, captured: bool, fresh: bool, ctx: &Ctx) -> Task<Message> {
        let ctrl = mods.control();
        // The field missed its focus (its surface came up late): it takes the key that
        // slipped past it, and the focus (N16 bug 2).
        if !captured
            && !self.busy()
            && let Some(text) = common::stray_text(&key, mods)
        {
            self.input(format!("{}{text}", self.prompt));
            return common::focus(FIELD);
        }
        match key {
            Key::Named(Named::Escape) => return self.close(),
            Key::Named(Named::Enter) if !fresh => {}
            Key::Named(Named::Enter) if ctrl => return self.run_command(ctx),
            Key::Named(Named::Enter) if !captured && !self.busy() => {
                let q = self.prompt.clone();
                return self.ask(&q, ctx);
            }
            Key::Named(Named::ArrowUp) if ctrl => self.select_command(-1),
            Key::Named(Named::ArrowDown) if ctrl => self.select_command(1),
            _ => {}
        }
        Task::none()
    }

    fn placeholder_note(&self) -> String {
        if !self.state.available {
            "nothing sent".into()
        } else if !self.sent_summary.is_empty() {
            format!("sent: {}", self.sent_summary)
        } else {
            format!("sends: {}", self.pending_summary())
        }
    }
}

/// Take what the chips may offer before the panel covers anything: the primary selection, the
/// clipboard (text, or an image saved as PNG) and, for Mod+/, a screenshot of the focused
/// output, taken side by side. Nothing here leaves the machine.
pub async fn capture(output: String, kind: &'static str) -> Capture {
    const SCRIPT: &str = r#"
        dir="$1"; output="$2"; kind="$3"
        mkdir -p "$dir" && chmod 700 "$dir"
        rm -f "$dir/selection.txt" "$dir/clipboard.txt" "$dir/clipboard.png" "$dir/screenshot.png"
        if [ "$kind" = "desktop" ] && command -v grim >/dev/null 2>&1; then
            { timeout 2 grim ${output:+-o "$output"} "$dir/screenshot.png" 2>/dev/null || timeout 2 grim "$dir/screenshot.png" 2>/dev/null; } &
        fi
        if [ "$kind" = "desktop" ] || [ "$kind" = "region" ]; then
            timeout 1 wl-paste --primary --no-newline > "$dir/selection.txt" 2>/dev/null
            types=$(timeout 1 wl-paste --list-types 2>/dev/null)
            img=$(printf '%s\n' "$types" | grep -m1 '^image/')
            if [ -n "$img" ]; then
                if [ "$img" = image/png ]; then
                    timeout 2 wl-paste --type image/png > "$dir/clipboard.png" 2>/dev/null
                else
                    timeout 2 wl-paste --type "$img" 2>/dev/null | magick - "png:$dir/clipboard.png" 2>/dev/null
                fi
            elif [ -n "$types" ]; then
                timeout 1 wl-paste --no-newline > "$dir/clipboard.txt" 2>/dev/null
            fi
        fi
        wait
    "#;
    let dir = ask::run_dir();
    let run = tokio::process::Command::new("bash")
        .args(["-c", SCRIPT, "claude-ask-capture"])
        .arg(&dir)
        .arg(&output)
        .arg(kind)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .kill_on_drop(true)
        .status();
    // never hold the panel back for long: open with what is there
    let _ = tokio::time::timeout(Duration::from_secs(3), run).await;
    read_capture(&dir)
}

/// What the capture script left in `dir`.
pub fn read_capture(dir: &std::path::Path) -> Capture {
    const LIMIT: usize = 20_000;
    let text = |name: &str| -> String {
        use std::io::Read;
        let Ok(f) = std::fs::File::open(dir.join(name)) else {
            return String::new();
        };
        let mut buf = Vec::new();
        let _ = f.take((LIMIT * 4) as u64).read_to_end(&mut buf);
        let s = String::from_utf8_lossy(&buf);
        if s.trim().is_empty() {
            String::new()
        } else {
            s.chars().take(LIMIT).collect()
        }
    };
    let image = |name: &str| -> Option<PathBuf> {
        let p = dir.join(name);
        p.metadata()
            .ok()
            .filter(|m| m.is_file() && m.len() > 0)
            .map(|_| p)
    };
    Capture {
        selection: text("selection.txt"),
        clipboard: text("clipboard.txt"),
        clipboard_image: image("clipboard.png"),
        screenshot: image("screenshot.png"),
    }
}

fn keys(event: iced::Event, status: event::Status, _: iced::window::Id) -> Option<Message> {
    match event {
        iced::Event::Keyboard(keyboard::Event::KeyPressed {
            key,
            modifiers,
            physical_key,
            repeat,
            ..
        }) => {
            // ctrl enter runs even where something else took the Enter
            let taken = status == event::Status::Captured;
            (!taken || matches!(key, Key::Named(Named::Enter | Named::Escape))).then_some(Message::Key(
                key,
                modifiers,
                taken,
                physical_key,
                repeat,
            ))
        }
        iced::Event::Keyboard(keyboard::Event::KeyReleased { physical_key, .. }) => {
            Some(Message::KeyUp(physical_key))
        }
        _ => None,
    }
}

// ---- drawing ----

fn pieces(text_: &str) -> Vec<Seg> {
    parse::inline(text_)
        .into_iter()
        .map(|Piece { text, code }| seg(text, if code { Ink::Iris } else { Ink::Text }))
        .collect()
}

fn prompt_prefix<'a>() -> Element<'a, Message> {
    rich([
        seg("@", Ink::Love),
        seg(" ~", Ink::Foam),
        seg(" »", Ink::Rose),
        seg(" ? ", Ink::Gold),
    ])
}

impl ClaudeAsk {
    fn answer<'a>(&'a self, max: f32) -> Element<'a, Message> {
        let s = &*self.state;
        let mut col = Column::new().spacing(10).width(Length::Fill);
        if !s.available && s.checked {
            col = col
                .push(text(Role::Body, "Claude Code is not set up on this machine.").wrap().width(Length::Fill))
                .push(
                    text(
                        Role::Caption,
                        "The ask panel runs the claude command on your own login. Turn on the Claude tools in CakeOS (or install Claude Code), run claude once in a terminal to log in, then press Mod+/ again. Nothing was sent.",
                    )
                    .ink(Ink::InkMuted)
                    .wrap()
                    .width(Length::Fill),
                );
        }
        if s.phase == Phase::Asking {
            col = col.push(
                text(Role::Body, format!("claude is thinking{}", ".".repeat(self.dots))).ink(Ink::Rose),
            );
        }
        if s.available {
            let several = self.commands().len() > 1;
            for block in &self.blocks {
                match block {
                    Block::Text(t) => {
                        col = col.push(rich(pieces(t)).map(|m: Message| m));
                    }
                    Block::Code(c) => {
                        let chosen = c.command.is_some()
                            && c.command
                                == Some(self.command_index.min(self.commands().len().saturating_sub(1)));
                        let lines: Vec<Vec<Seg>> = if c.lines.is_empty() {
                            vec![vec![seg(" ", Ink::Text)]]
                        } else {
                            c.lines.iter().map(|l| vec![seg(l.clone(), Ink::Text)]).collect()
                        };
                        let mut block_row = Row::new().spacing(8);
                        if several && c.runnable {
                            block_row = block_row
                                .push(text(Role::Body, if chosen { "»" } else { " " }).ink(Ink::Rose));
                        }
                        let code = container(code_block(lines)).width(Length::Fill);
                        let el: Element<'a, Message> = match c.command {
                            // a click chooses the command the gold button runs
                            Some(i) => haiiro_iced::card(i, code).on_press(Message::Choose(i)).into(),
                            None => code.into(),
                        };
                        col = col.push(block_row.push(el));
                    }
                }
            }
        }
        if s.phase == Phase::Error {
            let hint = parse::explain(&s.error);
            col = col
                .push(
                    text(
                        Role::Body,
                        if hint.is_empty() {
                            "Claude could not answer."
                        } else {
                            hint
                        },
                    )
                    .ink(Ink::Love)
                    .wrap()
                    .width(Length::Fill),
                )
                .push(
                    text(Role::Caption, s.error.clone())
                        .ink(Ink::InkMuted)
                        .wrap()
                        .width(Length::Fill),
                );
        }
        let scroller = haiiro_iced::list::scroll(col).id(iced::widget::Id::new(ANSWER));
        let mut out = Column::new()
            .spacing(10)
            .push(container(scroller).max_height(max));
        let has_command = self.command().is_some() && s.phase != Phase::Error;
        let continuing = s.phase == Phase::Done && !s.session_id.is_empty();
        if has_command || self.busy() || continuing {
            let mut buttons = Row::new().spacing(8);
            if has_command {
                let name = self
                    .terminal
                    .split_whitespace()
                    .next()
                    .unwrap_or("")
                    .rsplit('/')
                    .next()
                    .unwrap_or("")
                    .to_owned();
                buttons = buttons
                    .push(
                        InkButton::new(format!("run in {name}"))
                            .gold()
                            .disabled(s.phase != Phase::Done)
                            .on_press(Message::Run),
                    )
                    .push(InkButton::new("copy").muted().on_press(Message::Copy));
            }
            if self.busy() {
                buttons = buttons.push(InkButton::new("stop").muted().on_press(Message::Stop));
            }
            if continuing && s.available {
                buttons = buttons.push(
                    InkButton::new("continue in claude code")
                        .pine()
                        .on_press(Message::Continue),
                );
            }
            out = out.push(buttons);
        }
        out.into()
    }

    fn window<'a>(&'a self, max_height: f32) -> Element<'a, Message> {
        let s = &*self.state;
        let tone = if !s.available && s.checked {
            Ink::Gold
        } else if s.phase == Phase::Error {
            Ink::Love
        } else {
            Ink::Pine
        };
        let note = self.placeholder_note();
        let mut chip_row = Row::new()
            .spacing(6)
            .align_y(Alignment::Center)
            .push(caption("sending").ink(Ink::Muted));
        if self.chips.is_empty() {
            chip_row = chip_row.push(caption("nothing but the question").ink(Ink::InkMuted));
        }
        for chip in &self.chips {
            let id = chip.id;
            let toggle = Toggle::new(chip.on)
                .words(chip.label.clone(), chip.label.clone())
                .disabled(!s.available || self.busy())
                .on_toggle(move |_| Message::Chip(id));
            chip_row = chip_row.push(toggle);
        }
        let prompt = row![
            prompt_prefix(),
            TextInput::new(&self.prompt)
                .id(FIELD)
                .show_focus(false)
                // Enter is the panel's own key: the field can't tell it from ctrl enter
                .on_input(Message::Input),
        ]
        .align_y(Alignment::Center);
        let show_answer = s.phase != Phase::Compose || (!s.available && s.checked);
        let mut frame = Frame::new()
            .label("claude: ~/ask")
            .tone(tone)
            .width(PANEL_WIDTH)
            .gap(10.)
            .push(chip_row.wrap().vertical_spacing(6))
            .push(prompt);
        if show_answer {
            frame = frame.push(hr()).push(self.answer((max_height - 160.).max(120.)));
        }
        frame = frame.foot(hint("enter", "ask"));
        if note.chars().count() <= 36 {
            frame = frame.foot(hint("tab", "toggle context"));
        }
        frame = if self.command().is_some() {
            frame.foot(hint("ctrl enter", "run"))
        } else {
            frame.foot(hint("esc", "close"))
        };
        frame.foot_right(caption(note).ink(Ink::Muted)).into()
    }
}

impl Panel for ClaudeAsk {
    type Message = Message;

    fn name(&self) -> &'static str {
        "claudeAsk"
    }

    fn surfaces(&self, _: &Ctx) -> Vec<Surface> {
        if !self.mapped {
            return vec![];
        }
        vec![
            Surface::layer(
                "main",
                On::Focused,
                common::fullscreen(
                    Layer::Overlay,
                    if self.open {
                        KeyboardInteractivity::Exclusive
                    } else {
                        KeyboardInteractivity::None
                    },
                    BAR_HEIGHT as i32,
                ),
            )
            .namespace("claudeAsk"),
        ]
    }

    fn view<'a>(&'a self, surface: &SurfaceKey, ctx: &'a Ctx) -> Element<'a, Message> {
        let height = surface
            .output
            .as_ref()
            .and_then(|o| ctx.compositor.outputs.get(o))
            .and_then(|o| o.logical.as_ref())
            .map_or(1080., |g| haiiro_iced::access::px(g.height as f32));
        // room for the answer: the screen less the top margin and some air
        let max_height = height - BAR_HEIGHT - TOP - 80.;
        let window = Pixelate::new(opaque(self.window(max_height)), self.open)
            .reduced_motion(common::reduced_motion(ctx))
            .on_closed(Message::Closed);
        haiiro_iced::focus::walk(stack([
            // a click anywhere else closes it (the QML focus grab)
            mouse_area(Space::new().width(Length::Fill).height(Length::Fill))
                .on_press(Message::Close)
                .into(),
            container(window)
                .align_right(Length::Fill)
                .padding(iced::Padding {
                    top: TOP,
                    right: RIGHT,
                    ..iced::Padding::ZERO
                })
                .into(),
        ]))
    }

    fn update(&mut self, message: Message, ctx: &Ctx) -> Task<Message> {
        match message {
            Message::Ask(s) => return self.on_state(s),
            Message::Captured(c) => return self.captured(*c, ctx),
            Message::Input(t) => self.input(t),
            Message::Run => return self.run_command(ctx),
            Message::Copy => {
                if let Some(c) = self.command() {
                    common::copy_text(&c.script());
                }
            }
            Message::Stop => Handle::<Ask>::get().send(ask::Command::Stop),
            Message::Continue => return self.continue_in_claude_code(),
            Message::Chip(id) => {
                if self.state.available && !self.busy() {
                    for c in &mut self.chips {
                        if c.id == id {
                            c.on = !c.on;
                        }
                    }
                }
            }
            Message::Choose(i) => self.command_index = i,
            Message::Key(key, mods, captured, physical, repeat) => {
                let moved = moves();
                if std::mem::replace(&mut self.moved, moved) != moved {
                    self.held.clear();
                }
                let fresh = self.held.press(&physical, repeat);
                return self.key(key, mods, captured, fresh, ctx);
            }
            Message::KeyUp(physical) => self.held.release(&physical),
            Message::Launcher(text) => return self.open_with(Kind::Bare, text, ctx),
            Message::Close => return self.close(),
            Message::Closed => {
                if !self.open {
                    self.mapped = false;
                }
            }
            Message::Dots => self.dots = (self.dots + 1) % 4,
            Message::Done => {}
        }
        Task::none()
    }

    fn event(&mut self, event: &Event, ctx: &Ctx) -> Task<Message> {
        match event {
            Event::Enabled(false) => {
                self.open = false;
                self.mapped = false;
                self.capturing = false;
                Task::none()
            }
            // switching Claude off closes the panel and nothing opens while it is off
            Event::Config => {
                let enabled = ctx.config.claude.enable;
                let was = std::mem::replace(&mut self.enabled, enabled);
                if was && !enabled && (self.open || self.capturing) {
                    return self.close();
                }
                Task::none()
            }
            Event::Enabled(true) => {
                self.enabled = ctx.config.claude.enable;
                Task::none()
            }
            _ => Task::none(),
        }
    }

    fn subscription(&self, ctx: &Ctx) -> Subscription<Message> {
        let mut subs = vec![services::watch::<Ask>(ctx).map(Message::Ask)];
        // a dot every 250ms while waiting, stepped like everything else
        if self.state.phase == Phase::Asking && self.open {
            subs.push(iced::time::every(Duration::from_millis(250)).map(|_| Message::Dots));
        }
        Subscription::batch(subs)
    }

    fn keys(&self, _: &Ctx) -> Subscription<Message> {
        if self.open {
            event::listen_with(keys)
        } else {
            Subscription::none()
        }
    }

    fn targets(&self) -> &'static [&'static str] {
        &["claudeAsk"]
    }

    fn ipc(&mut self, call: &Checked, ctx: &Ctx) -> Answer<Message> {
        let task = match call.function() {
            "toggle" => self.toggle(ctx),
            "open" => {
                if self.open {
                    Task::none()
                } else {
                    self.open_with(Kind::Desktop, String::new(), ctx)
                }
            }
            "close" => self.close(),
            // like the launcher's `?`: no context, sent right away
            "ask" => {
                if !ctx.config.claude.enable {
                    return Answer::ok(Task::none());
                }
                let text = call.str_arg(0).to_owned();
                // words about the calendar or music go to a card first
                if super::cards::route(&text) {
                    return Answer::ok(Task::none());
                }
                Task::perform(
                    common::sleep(Duration::from_millis(LAUNCHER_DELAY_MS)),
                    move |_| Message::Launcher(text.clone()),
                )
            }
            // like the region tools: a PNG of a region
            "region" => {
                let path = PathBuf::from(call.str_arg(0));
                let size = |i: usize| call.args.get(i).and_then(|a| a.as_int()).unwrap_or(0).max(0) as u32;
                self.open_with(Kind::Region(path, size(1), size(2)), String::new(), ctx)
            }
            _ => return Answer::Pass,
        };
        Answer::ok(task)
    }

    fn shortcuts(&self) -> &'static [&'static str] {
        &["claudeAskToggle"]
    }

    fn shortcut(&mut self, name: &str, pressed: bool, ctx: &Ctx) -> Task<Message> {
        if name == "claudeAskToggle" && pressed {
            return self.toggle(ctx);
        }
        Task::none()
    }
}

#[cfg(test)]
impl ClaudeAsk {
    /// Open, as after Mod+/, without the services behind it.
    pub(crate) fn opened() -> ClaudeAsk {
        ClaudeAsk {
            open: true,
            mapped: true,
            ..Default::default()
        }
    }
}

#[cfg(test)]
mod tests;
