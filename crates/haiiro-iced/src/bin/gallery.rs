//! haiiro-gallery: every part of the kit, page by page, in its states.
//!
//! `haiiro-gallery [--page <name>]`, `haiiro-gallery --list-pages`. Tab walks the focus,
//! F1..F11 switch pages, `p` replays the pixelate on the pixelate page. On the `padfocus` page
//! the keyboard stands in for a pad: arrows are the D-pad, Enter A, Escape B, `x` X, `y` Y,
//! `q`/`e` LB/RB, `z`/`c` LT/RT, `m` Menu, `k`/`j` the right stick down/up. On `padkeyboard`
//! (F12) the same keys go to the on-screen keyboard, plus `v` View; `w`/`a`/`s`/`d` push the
//! left stick and `i`/`l` the right stick sideways.

use haiiro_iced::iced::keyboard::{self, Key, key::Named};
use haiiro_iced::iced::widget::{Column, Row, Space, column, container, row, stack};
use haiiro_iced::iced::{Element, Length, Padding, Subscription, Task};
use haiiro_iced::pixel::{self, Glyph};
use haiiro_iced::shell::{self, Day, Osd, Ws};
use haiiro_iced::*;
use std::time::Instant;

const PAGES: [&str; 13] = [
    "type",
    "controls",
    "fields",
    "lists",
    "table",
    "overlays",
    "bar",
    "free",
    "pixelate",
    "pad",
    "padfocus",
    "padkeyboard",
    "padterminal",
];

struct Gallery {
    page: usize,
    wifi: bool,
    dnd: bool,
    seg: usize,
    tab: usize,
    pick: Option<usize>,
    volume: f32,
    bright: f32,
    user: String,
    port: String,
    secret: String,
    note: String,
    search: String,
    row: usize,
    todo: [bool; 3],
    shown: bool,
    pad: pad::Pad,
    said: String,
    keyboard: pad::Keyboard,
    terminal: pad::Keyboard,
    typed: String,
    caret: usize,
}

#[derive(Debug, Clone)]
enum Message {
    Page(usize),
    Wifi(bool),
    Dnd(bool),
    Seg(usize),
    Tab(usize),
    Pick(usize),
    Volume(f32),
    Bright(f32),
    User(String),
    Port(String),
    Secret(String),
    Note(String),
    Search(String),
    Row(usize),
    Todo(usize),
    Replay,
    Noop,
    PadInput(pad::Input),
    PadTick(Instant),
    PadEvent(pad::Event),
    Said(String),
}

impl Gallery {
    fn new(page: usize) -> Self {
        Self {
            page,
            wifi: true,
            dnd: false,
            seg: 1,
            tab: 0,
            pick: Some(2),
            volume: 64.,
            bright: 45.,
            user: "kuro".into(),
            port: "80a".into(),
            secret: "hunter2".into(),
            note: "pack the tent\nbuy rice".into(),
            search: String::new(),
            row: 1,
            todo: [true, false, false],
            shown: true,
            pad: {
                let mut p = pad::Pad::default();
                p.set_focus(Some(pad::Id::from("tile-0")));
                p
            },
            said: "nothing yet".into(),
            keyboard: {
                // as on D0's board: left stick on e, right stick on l
                let mut k = pad::Keyboard::new();
                k.open();
                for (a, v) in [(pad::Axis::LeftY, -0.8), (pad::Axis::RightX, 0.5)] {
                    k.input(pad::Input::Axis(a, v));
                }
                k
            },
            terminal: {
                // as on SeancePadKeys: the ctl layer, on ^C and up
                let mut k = pad::Keyboard::for_terminal();
                k.open();
                k.tap(pad::keyboard::Tap::Layer(pad::keyboard::Layer::Control));
                for (a, v) in [
                    (pad::Axis::LeftY, -0.8),
                    (pad::Axis::RightX, -0.4),
                    (pad::Axis::RightY, -0.8),
                ] {
                    k.input(pad::Input::Axis(a, v));
                }
                k
            },
            typed: "moonlake-21".into(),
            caret: 11,
        }
    }

    fn update(&mut self, message: Message) -> Task<Message> {
        match message {
            Message::Page(p) => self.page = p.min(PAGES.len() - 1),
            Message::Wifi(v) => self.wifi = v,
            Message::Dnd(v) => self.dnd = v,
            Message::Seg(v) => self.seg = v,
            Message::Tab(v) => self.tab = v,
            Message::Pick(v) => self.pick = Some(v),
            Message::Volume(v) => self.volume = v,
            Message::Bright(v) => self.bright = v,
            Message::User(v) => self.user = v,
            Message::Port(v) => self.port = v,
            Message::Secret(v) => self.secret = v,
            Message::Note(v) => self.note = v,
            Message::Search(v) => self.search = v,
            Message::Row(v) => self.row = v,
            Message::Todo(i) => self.todo[i] = !self.todo[i],
            Message::Replay => {
                self.shown = !self.shown;
            }
            Message::Noop => {}
            Message::PadInput(input) if PAGES[self.page] == "padkeyboard" => {
                if !self.keyboard.is_open() {
                    if input == pad::Input::Pressed(pad::Button::A) {
                        self.keyboard.open();
                    }
                    return Task::none();
                }
                for key in self.keyboard.input(input) {
                    let done = pad::keyboard::apply(&key, &mut self.typed, &mut self.caret);
                    self.said = format!("{key:?}: {done:?}");
                }
                return pad::keyboard::caret_task("osk-field", self.caret);
            }
            Message::PadInput(input) if PAGES[self.page] == "padterminal" => {
                if !self.terminal.is_open() && input == pad::Input::Pressed(pad::Button::X) {
                    self.terminal.open();
                    return Task::none();
                }
                if let Some(key) = self.terminal.input(input).last() {
                    self.said = format!("{key:?}");
                }
            }
            Message::PadInput(input) => {
                let cmds = self.pad.input(input, Instant::now());
                return self.pad_cmds(cmds);
            }
            Message::PadTick(now) => {
                let cmds = self.pad.tick(now);
                return self.pad_cmds(cmds);
            }
            Message::PadEvent(e) => self.pad.apply(e, Instant::now()),
            Message::Said(s) => self.said = s,
        }
        Task::none()
    }

    fn pad_cmds(&mut self, cmds: Vec<pad::Cmd>) -> Task<Message> {
        Task::batch(cmds.into_iter().map(|cmd| match cmd {
            pad::Cmd::B => Task::done(Message::Said("B: back".into())),
            pad::Cmd::Y => Task::done(Message::Said("Y: search".into())),
            pad::Cmd::Menu => Task::done(Message::Said("Menu: options".into())),
            pad::Cmd::Tab(t) => Task::done(Message::Said(format!("tab {t:+}"))),
            pad::Cmd::HoldDone(id) => Task::batch([
                Task::done(Message::Said(format!("held A on {id}: rumble"))),
                pad::perform(&self.pad, pad::Cmd::HoldDone(id), Message::PadEvent),
            ]),
            cmd => pad::perform(&self.pad, cmd, Message::PadEvent),
        }))
    }

    fn view(&self) -> Element<'_, Message> {
        focus::walk(self.page())
    }

    fn page(&self) -> Element<'_, Message> {
        let page = match PAGES[self.page] {
            "type" => self.type_page(),
            "controls" => self.controls(),
            "fields" => self.fields(),
            "lists" => self.lists(),
            "table" => self.table(),
            "overlays" => return self.overlays(),
            "bar" => return self.bar_page(),
            "free" => return self.free_page(),
            "pad" => self.pad_page(),
            "padfocus" => self.pad_focus_page(),
            "padkeyboard" => return self.pad_keyboard_page(),
            "padterminal" => return self.pad_terminal_page(),
            _ => self.pixelate_page(),
        };
        on_base(page)
    }

    fn subscription(&self) -> Subscription<Message> {
        Subscription::batch([
            keyboard::listen().filter_map(|e| match e {
                keyboard::Event::KeyPressed {
                    key: Key::Named(n), ..
                } => {
                    use Named::*;
                    let i = [F1, F2, F3, F4, F5, F6, F7, F8, F9, F10, F11, F12]
                        .iter()
                        .position(|k| *k == n)?;
                    Some(Message::Page(i))
                }
                keyboard::Event::KeyPressed {
                    key: Key::Character(c),
                    ..
                } if c == "p" => Some(Message::Replay),
                _ => None,
            }),
            if matches!(PAGES[self.page], "padkeyboard" | "padterminal") {
                keyboard::listen().filter_map(key_to_osk).map(Message::PadInput)
            } else if PAGES[self.page] == "padfocus" {
                Subscription::batch([
                    keyboard::listen().filter_map(key_to_pad).map(Message::PadInput),
                    self.pad.subscription().map(Message::PadTick),
                ])
            } else {
                Subscription::none()
            },
        ])
    }

    /// The on-screen keyboard under a password field, as on D0's PadKeyboard board.
    fn pad_keyboard_page(&self) -> Element<'_, Message> {
        let field = row![
            text(Role::Nav, "password").ink(Ink::Gold),
            TextInput::new(&self.typed)
                .id("osk-field")
                .boxed()
                .show_focus(true)
                .on_input(Message::Secret)
                .width(Length::Fixed(520.)),
        ]
        .spacing(24)
        .align_y(haiiro_iced::iced::Alignment::Center);
        let window = Frame::new()
            .label("settings: ~/network/wi-fi")
            .width(Length::Fill)
            .push(field)
            .push(caption(format!(
                "{} typed · the lit key on each side is where that stick points · {}",
                self.typed.chars().count(),
                self.said
            )));
        let top = container(window)
            .padding(32)
            .width(Length::Fill)
            .height(Length::Fill);
        container(column![top, pad::keyboard::view(&self.keyboard, pad::Kind::One)])
            .width(Length::Fill)
            .height(Length::Fill)
            .style(|_| container::Style::default().background(Ink::Base.color()))
            .into()
    }

    /// The keyboard for a terminal, as on the SeancePadKeys board.
    fn pad_terminal_page(&self) -> Element<'_, Message> {
        let top = container(body(format!("typed last: {}", self.said)))
            .padding(32)
            .width(Length::Fill)
            .height(Length::Fill);
        container(column![top, pad::keyboard::view(&self.terminal, pad::Kind::One)])
            .width(Length::Fill)
            .height(Length::Fill)
            .style(|_| container::Style::default().background(Ink::Surface.color()))
            .into()
    }

    fn type_page(&self) -> Element<'_, Message> {
        let roles = Frame::new()
            .gap(8.)
            .label("type: ~/roles")
            .width(560)
            .push(display("haiiro", 64.).title_shadow())
            .push(text(Role::Nav, "Nav 32 · the quick panel"))
            .push(text(Role::ValueLg, "Value 20 · 41.8 GiB"))
            .push(text(
                Role::Body,
                "Body 16 · Light glimmers from the stars. 灰色の空",
            ))
            .push(text(Role::HeadingSm, "heading 14"))
            .push(text(Role::Code, "code 14 · nix build .#hecate"))
            .push(text(Role::Small, "small 13 · as of 04:00"))
            .push(label("label 12 · last played"))
            .push(caption("caption 12 · a hint under a field"))
            .push(text(Role::Badge, "badge 11"))
            .push(
                text(
                    Role::Body,
                    "a very long line that is cut at whole cells when it runs out of room in its box",
                )
                .truncate()
                .width(Length::Fill),
            );
        let inks = Frame::new().label("type: ~/inks").width(560).push(
            Row::with_children(
                [
                    Ink::Text,
                    Ink::Subtle,
                    Ink::Muted,
                    Ink::Love,
                    Ink::Gold,
                    Ink::Rose,
                    Ink::Pine,
                    Ink::Foam,
                    Ink::Iris,
                ]
                .into_iter()
                .map(|i| text(Role::Body, format!("{i:?}").to_lowercase()).ink(i).into()),
            )
            .spacing(12)
            .wrap(),
        );
        let voice = Frame::new()
            .gap(8.)
            .label_segs([seg("shell: ", Ink::Text), seg("~/voice", Ink::Foam)])
            .width(560)
            .push(shell::heading("headings and narration", true))
            .push(rich(
                PromptLine::shell("~/src/cakeos", "nix")
                    .arg("build")
                    .arg(".#iso")
                    .segments(),
            ))
            .push(shell::narration(
                "Nothing here yet. The shelf is bare, and the lamp is still on.",
                false,
            ))
            .push(shell::loading("Fetching the roster", 0))
            .push(shell::narration("The server did not answer. It said 502.", true))
            .push(
                row![
                    InkButton::new("retry").gold().on_press(Message::Noop),
                    InkButton::new("dismiss").muted().on_press(Message::Noop),
                    shell::saved("saved.")
                ]
                .spacing(8)
                .align_y(iced::Alignment::Center),
            )
            .push(shell::heading("code", false))
            .push(shell::code_block(vec![
                vec![
                    seg("$ ", Ink::Subtle),
                    seg("nix", Ink::Gold),
                    seg(" build .#hecate", Ink::Iris),
                ],
                vec![seg("- border.width = 2;", Ink::Love)],
                vec![seg("+ border.width = 5;", Ink::Foam)],
                vec![
                    seg("# a comment", Ink::Subtle),
                    seg(" fn ", Ink::Foam),
                    seg("main", Ink::Rose),
                    seg("() { ", Ink::Subtle),
                    seg("42", Ink::Iris),
                    seg(" }", Ink::Subtle),
                ],
            ]));
        const HUNGARIAN: &str = "Árvíztűrő tükörfúrógép. ŐŰÖÜ őűöü";
        const POLISH: &str = "Zażółć gęślą jaźń. ĄĆĘŁŃŚŹŻ";
        // not in Cantrip: from Unifont, and the bars stay in one column
        const OTHERS: &str = "Привет λ 日本語 ≤ √ № ⠿ |";
        let mut styles = Frame::new().gap(8.).label("type: ~/styles").width(560);
        for (name, bold, italic) in [
            ("regular", false, false),
            ("bold", true, false),
            ("italic", false, true),
            ("bold italic", true, true),
        ] {
            let line = |words: &str| {
                let mut line = body(words);
                if bold {
                    line = line.bold();
                }
                if italic {
                    line = line.italic();
                }
                line
            };
            styles = styles
                .push(label(name))
                .push(line(HUNGARIAN))
                .push(line(POLISH))
                .push(line(OTHERS));
        }
        row![
            column![roles, inks].spacing(24),
            column![voice, styles].spacing(24)
        ]
        .spacing(24)
        .into()
    }

    fn controls(&self) -> Element<'_, Message> {
        let buttons = Frame::new()
            .gap(8.)
            .label("controls: ~/buttons")
            .width(600)
            .push(label("ink buttons"))
            .push(
                row![
                    InkButton::new("apply").gold().on_press(Message::Noop),
                    InkButton::new("delete").love().on_press(Message::Noop),
                    InkButton::new("cancel").muted().on_press(Message::Noop),
                    InkButton::new("open").pine().on_press(Message::Noop),
                    InkButton::new("done").foam().on_press(Message::Noop),
                    InkButton::new("flat").flat().on_press(Message::Noop),
                ]
                .spacing(8),
            )
            .push(
                row![
                    InkButton::new("focused")
                        .gold()
                        .show_focus(true)
                        .on_press(Message::Noop),
                    InkButton::new("disabled").gold().disabled(true),
                    InkButton::new("on").flat().on(true).on_press(Message::Noop),
                ]
                .spacing(8),
            )
            .push(label("chips, toggles, badges"))
            .push(
                row![
                    chip("context", true),
                    chip("screen", false),
                    Toggle::new(self.wifi).on_toggle(Message::Wifi),
                    Toggle::new(self.dnd)
                        .words("quiet", "loud")
                        .on_toggle(Message::Dnd),
                    Toggle::new(true).disabled(true),
                    Toggle::new(false).show_focus(true).on_toggle(Message::Dnd),
                ]
                .spacing(8)
                .align_y(iced::Alignment::Center),
            )
            .push(
                row![
                    badge("new", Ink::Text),
                    badge("beta", Ink::Iris),
                    status_badge(Status::Ok, "synced"),
                    status_badge(Status::Busy, "pushing"),
                    status_badge(Status::Warn, "stale"),
                    status_badge(Status::Bad, "failed"),
                    status_badge(Status::Off, "off"),
                    keycap("enter"),
                    keycap("mod+j"),
                ]
                .spacing(8)
                .align_y(iced::Alignment::Center),
            );
        let choices = Frame::new()
            .gap(8.)
            .label("controls: ~/choices")
            .width(600)
            .push(label("segmented, spin, tabs"))
            .push(
                row![
                    segmented(["day", "week", "month"], self.seg, Message::Seg),
                    spin(format!("{}", 3 + self.seg), 3, |_| Message::Noop),
                ]
                .spacing(24)
                .align_y(iced::Alignment::Center),
            )
            .push(tab_bar(
                ["general", "display", "input", "sound", "about"],
                self.tab,
                Message::Tab,
            ))
            .push(label("select"))
            .push(
                row![
                    Select::new(["us", "jp", "hu", "de"], self.pick, Message::Pick),
                    Select::new(Vec::<Choice>::new(), None, |_| Message::Noop)
                        .placeholder("no layouts")
                        .disabled(true),
                    Select::new(["eDP-1", "DP-2"], None, |_| Message::Noop).bad(true),
                ]
                .spacing(16),
            )
            .push(label("sliders"))
            .push(slider_row(
                "volume",
                Slider::new(0.0..=100.0, self.volume, Message::Volume),
            ))
            .push(slider_row(
                "bright",
                Slider::new(0.0..=100.0, self.bright, Message::Bright).show_focus(true),
            ))
            .push(slider_row(
                "off",
                Slider::new(0.0..=100.0, 30., |_| Message::Noop).disabled(true),
            ));
        let open = Frame::new()
            .gap(8.)
            .label("controls: ~/select-open")
            .width(300)
            .push(
                Select::new(
                    vec![
                        Choice::new("us").meta("qwerty"),
                        Choice::new("jp").meta("kana"),
                        Choice::new("hu").meta("qwertz"),
                        Choice::new("dvorak").disabled(true),
                    ],
                    Some(1),
                    Message::Pick,
                )
                .show_open(true),
            )
            .push(Space::new().height(160));
        row![column![buttons, choices].spacing(24), open]
            .spacing(24)
            .into()
    }

    fn fields(&self) -> Element<'_, Message> {
        let prompts = Frame::new()
            .gap(8.)
            .label("setup: ~/account")
            .width(600)
            .push(label("the big prompt"))
            .push(row![
                rich_role(
                    Role::Nav,
                    [seg("@ ", Ink::Love), seg("~ ", Ink::Foam), seg("» ", Ink::Rose)],
                ),
                TextInput::new(&self.search)
                    .big()
                    .id("big")
                    .on_input(Message::Search),
            ])
            .push(label("prompt fields"))
            .push(
                TextInput::new(&self.user)
                    .prompt("attic", "user")
                    .on_input(Message::User)
                    .show_focus(true),
            )
            .push(field_with_note(
                TextInput::new(&self.port)
                    .prompt("attic", "port")
                    .on_input(Message::Port)
                    .filter(Filter::Digits),
                Some("1-65535"),
                Some("a port is a number"),
            ))
            .push(
                TextInput::new(&self.secret)
                    .prompt("attic", "pin")
                    .secret()
                    .on_input(Message::Secret),
            )
            .push(
                TextInput::new("")
                    .prompt("attic", "bucket")
                    .placeholder("cakeos-cache")
                    .on_input(Message::User),
            )
            .push(label("box fields"))
            .push(
                row![
                    TextInput::new(&self.search)
                        .boxed()
                        .placeholder("search")
                        .on_input(Message::Search),
                    TextInput::new("8080").boxed().num().on_input(Message::Port),
                ]
                .spacing(12),
            )
            .push(
                row![
                    TextInput::new("read only").boxed().read_only(true),
                    TextInput::new("disabled").boxed().disabled(true),
                ]
                .spacing(12),
            )
            .push(field_with_note(
                TextInput::new("bad value").boxed().on_input(Message::Search),
                None,
                Some("not a hostname"),
            ));
        let area = Frame::new()
            .gap(8.)
            .label("notes: ~/today")
            .width(520)
            .push(label("text area"))
            .push(area_with_meta(
                TextArea::area(&self.note, 5)
                    .on_input(Message::Note)
                    .show_focus(true),
                &self.note,
                Some(120),
            ))
            .push(area_with_meta(
                TextArea::area("", 3).placeholder("write something"),
                "",
                None,
            ));
        row![prompts, area].spacing(24).into()
    }

    fn lists(&self) -> Element<'_, Message> {
        let rows = Frame::new()
            .gap(8.)
            .label("launch: ~/apps")
            .width(460)
            .push(
                TextInput::new(&self.search)
                    .prompt("hecate", "run")
                    .placeholder("type to search")
                    .on_input(Message::Search),
            )
            .push(list((0..5).map(|i| {
                let names = [
                    "kitty",
                    "zen browser",
                    "dolphin",
                    "steam",
                    "a name long enough to be cut with an ellipsis",
                ];
                let metas = ["terminal", "web", "files", "games", "app"];
                ListRow::new(names[i])
                    .meta(metas[i])
                    .selected(i == self.row)
                    .active(i == 3)
                    .disabled(i == 2)
                    .on_press(Message::Row(i))
                    .into()
            })))
            .push(hr())
            .push(stage_list([
                ("partition the disk", StageState::Done),
                ("copy the flake", StageState::Done),
                ("build the system", StageState::Running),
                ("install the boot loader", StageState::Waiting),
            ]))
            .push(stage_list([("write gen/cakeos.nix", StageState::Failed)]));
        let jobs = Frame::new()
            .gap(8.)
            .label("jobs: ~/progress")
            .width(460)
            .push(progress_stack([
                progress("waiting", "0 / 12", Job::Waiting),
                progress("hashing", "3 / 12", Job::Preparing(0.25)),
                progress("copying", "7 / 12", Job::Running(0.58)),
                progress("done", "12 / 12", Job::Done),
                progress("failed", "", Job::Failed(0.4, "disk full".into())),
            ]))
            .push(shell::heading("settings", false))
            .push(
                SettingRow::new("wi-fi")
                    .description("Joins known networks by itself.")
                    .control(Toggle::new(self.wifi).on_toggle(Message::Wifi))
                    .first(),
            )
            .push(
                SettingRow::new("do not disturb")
                    .description("Only gold toasts break through.")
                    .control(Toggle::new(self.dnd).on_toggle(Message::Dnd)),
            )
            .push(
                SettingRow::new("bluetooth")
                    .description("No adapter found.")
                    .control(Toggle::new(false).disabled(true))
                    .disabled(true),
            );
        let facts = Frame::new()
            .gap(8.)
            .label("attic: ~/status")
            .width(300)
            .push(shell::kv_sheet(vec![
                (
                    "endpoint".into(),
                    body("https://attic.example").wrap().width(Length::Fill).into(),
                ),
                ("public key".into(), body("cakeos:Zm9v…").ink(Ink::Iris).into()),
                ("state".into(), status_badge(Status::Ok, "serving")),
            ]))
            .push(shell::stat_tile(
                "stored",
                "41.8",
                Some("GiB".into()),
                Some("of 100 GiB, as of 04:00".into()),
                false,
            ))
            .push(shell::stat_tile(
                "hits",
                "--",
                None,
                Some("no requests yet".into()),
                true,
            ));
        row![rows, jobs, facts].spacing(24).into()
    }

    fn table(&self) -> Element<'_, Message> {
        let players = [
            ("Pebblewick", "survival", "212 h", "19 Nov 2026"),
            ("Saltmarsh", "creative", "171 h", "18 Nov 2026"),
            ("Kelpie", "survival", "40 h", "2 Nov 2026"),
            ("Thistledown", "hardcore", "9 h", "28 Oct 2026"),
        ];
        let t = DataTable::new([
            col("player"),
            col("server"),
            col("playtime").right(),
            col("last seen").right(),
        ])
        .rows(
            players
                .iter()
                .map(|p| vec![p.0.into(), p.1.into(), p.2.into(), p.3.into()]),
        )
        .selected(Some(self.row.min(3)))
        .on_select(Message::Row);
        let f = Frame::new()
            .gap(8.)
            .label_segs([seg("fish: ", Ink::Text), seg("~/players", Ink::Foam)])
            .width(720)
            .push(t)
            .push(pager("1–4 of 312", None, Some(Message::Noop)));
        let cal = Frame::new()
            .gap(8.)
            .label("calendar: ~/december")
            .width(360)
            .push(shell::calendar(
                ["mo", "tu", "we", "th", "fr", "sa", "su"],
                (0..35)
                    .map(|i| {
                        let d: i32 = i;
                        let (label, kind) = if d < 31 {
                            let n = d + 1;
                            let kind = match n {
                                8 => Day::Today,
                                12 | 24 => Day::Event,
                                _ => Day::Plain,
                            };
                            (n.to_string(), kind)
                        } else {
                            ((d - 30).to_string(), Day::Other)
                        };
                        (label, kind)
                    })
                    .collect(),
            ));
        row![f, cal].spacing(24).into()
    }

    fn overlays(&self) -> Element<'_, Message> {
        let toasts = [
            Toast::new("critical")
                .urgency(Urgency::Critical)
                .title("battery low")
                .body("8% left. Plug in, or the machine sleeps at 3%.")
                .action(InkButton::new("saver mode").gold().on_press(Message::Noop))
                .action(InkButton::new("dismiss").muted().on_press(Message::Noop))
                .into(),
            Toast::new("discord")
                .placeholder_art()
                .title("Kuro")
                .body("are we still on for tonight?")
                .into(),
            permission_toast(
                "~/src/cakeos",
                "nix build",
                Message::Noop,
                Message::Noop,
                Message::Noop,
            ),
            done_toast("~/src/hecate-greetd", "2 files changed · tests pass"),
        ];
        let toasts = toast_stack(toasts.into_iter().enumerate());
        let osds = column![
            osd(Osd::Level("vol".into(), self.volume)),
            osd(Osd::State("mic".into(), "muted".into(), true)),
            osd(Osd::Layout("us".into(), "jp".into())),
        ]
        .spacing(28);
        let tips = column![
            tip(
                vec![
                    vec![plain("toggle grid view")],
                    vec![seg("hotkey ", Ink::Subtle), seg("G", Ink::Text)]
                ],
                false
            ),
            tip(
                vec![vec![
                    plain("Runs "),
                    seg("nix build", Ink::Iris),
                    plain(" and "),
                    seg("never", Ink::Gold),
                    plain(" switches the system by itself.")
                ]],
                false
            ),
            with_tip(
                InkButton::new("hover me").pine().on_press(Message::Noop),
                tip(vec![vec![plain("a tooltip, 8px under its control")]], false)
            ),
        ]
        .spacing(16);
        let base = on_base(row![toasts, osds, tips].spacing(32));
        let dialog = modal_frame("confirm: ~/store/delete", false)
            .love()
            .push(shell::narration(
                "Deleting the store item drops 3.2 GiB of builds. Machines fetch them again from the cache.",
                false,
            ))
            .push(button_row([
                InkButton::new("delete").love().on_press(Message::Noop).into(),
                InkButton::new("cancel")
                    .muted()
                    .show_focus(true)
                    .on_press(Message::Noop)
                    .into(),
            ]))
            .foot(hint("esc", "cancel"))
            .foot(hint("enter", "delete"));
        // the modal covers the lower right only, over a page of its own, so the toasts stay
        // readable beside it and the veil has something to dim
        let behind = Frame::new()
            .gap(8.)
            .label("store: ~/items")
            .width(Length::Fill)
            .height(Length::Fill)
            .push(list((0..8).map(|i| {
                ListRow::new(format!("nixos-system-cakeos-{}", 26050 + i))
                    .meta(format!("{}.{} GiB", 3 + i % 3, i))
                    .selected(i == 2)
                    .into()
            })));
        let over = modal(behind, dialog, Message::Noop);
        stack![
            base,
            row![
                Space::new().width(Length::FillPortion(1)),
                container(over)
                    .width(Length::FillPortion(1))
                    .height(Length::Fill)
                    .padding(Padding {
                        top: 280.,
                        right: 24.,
                        bottom: 24.,
                        left: 0.
                    }),
            ]
        ]
        .into()
    }

    fn bar_page(&self) -> Element<'_, Message> {
        let mut right: Vec<Element<'_, Message>> = vec![
            shell::bar_playing("♪ inertia — Kensuke Ushio"),
            shell::tray(vec![
                shell::tray_icon(None, Dith::Muted),
                shell::tray_icon(None, Dith::Low),
                shell::tray_icon(None, Dith::Pine),
            ]),
            text(Role::Body, "↑3").ink(Ink::Gold).into(),
            body("us").into(),
            shell::bar_value("vol", "64"),
            shell::bar_value("wlan", "72"),
            shell::bar_value("bat", "87%"),
        ];
        right.push(ink_block("3", Ink::Love));
        let top = bar(
            vec![
                shell::bar_mark(),
                shell::workspaces(
                    [
                        ("1", Ws::Busy),
                        ("2", Ws::On),
                        ("3", Ws::Busy),
                        ("4", Ws::Urgent),
                        ("5", Ws::Empty),
                    ]
                    .map(|(n, w)| (n.to_string(), w)),
                    |_| Message::Noop,
                ),
                shell::bar_title("kitty: ~/src/wl-hex"),
            ],
            shell::bar_clock("21:34", "thu 19 nov"),
            right,
        );
        let media = Frame::new()
            .gap(8.)
            .label_segs([seg("♪ ", Ink::Iris), seg("media: spotify", Ink::Text)])
            .width(420)
            .push(
                row![
                    container(dith(Dith::Pine).size(96., 96.)),
                    column![
                        text(Role::Body, "inertia").ink(Ink::Text),
                        text(Role::Body, "Kensuke Ushio").ink(Ink::Subtle),
                        Space::new().height(8),
                        pixel::playline(0.42),
                        row![caption("1:42"), Space::new().width(Length::Fill), caption("4:05")],
                    ]
                    .spacing(4)
                    .width(Length::Fill),
                ]
                .spacing(16),
            )
            .push(
                row![
                    transport(
                        true,
                        Some(Message::Noop),
                        Some(Message::Noop),
                        Some(Message::Noop),
                        false
                    ),
                    chip("shuffle", false),
                    chip("repeat", true),
                ]
                .spacing(12)
                .align_y(iced::Alignment::Center),
            )
            .push(row![transport(
                false,
                None,
                Some(Message::Noop),
                Some(Message::Noop),
                true
            )]);
        let cards = Frame::new()
            .gap(8.)
            .label("overview: ~/windows")
            .width(500)
            .push(
                row![
                    shell::preview_card(
                        dith(Dith::Low).width(Length::Fill).height(Length::Fill),
                        "kitty: ~/src/wl-hex",
                        true,
                        Message::Noop
                    ),
                    shell::preview_card(
                        dith(Dith::Muted).width(Length::Fill).height(Length::Fill),
                        "zen: haiiro design system",
                        false,
                        Message::Noop
                    ),
                ]
                .spacing(8),
            )
            .push(shell::session_card(
                vec![
                    rich(vec![
                        seg("~/src/cakeos", Ink::Foam),
                        seg(" wants to run ", Ink::Text),
                        seg("nix build", Ink::Gold),
                    ]),
                    row![
                        InkButton::new("allow").gold().on_press(Message::Noop),
                        InkButton::new("deny").love().on_press(Message::Noop)
                    ]
                    .spacing(8)
                    .into(),
                ],
                true,
            ))
            .push(shell::session_card(
                vec![rich(vec![
                    seg("~/src/hecate", Ink::Foam),
                    seg(" is thinking", Ink::Subtle),
                ])],
                false,
            ));
        column![top, on_base(row![media, cards].spacing(24))].into()
    }

    fn free_page(&self) -> Element<'_, Message> {
        let clock = FreeWidget::new("date +%H:%M")
            .push(shell::display_title("21:34", 96.))
            .push(free(Role::Code, "thursday 19 november").ink(Ink::Subtle));
        let uptime = FreeWidget::new("uptime")
            .push(free(Role::Nav, "3h 12m"))
            .push(free(Role::Code, "up since 18:22 · load 0.42").ink(Ink::Subtle))
            .push(pixel::cells(25, 11).large())
            .push(free(Role::Caption, "one square is 4%").ink(Ink::Subtle));
        let weather = FreeWidget::new("weather")
            .art(Glyph::Cloud.art())
            .push(free(Role::Nav, "7°").ink(Ink::Foam))
            .push(free(Role::Code, "drizzle, then clear").ink(Ink::Subtle))
            .push(pixel::rain(
                ["18", "19", "20", "21", "22", "23"]
                    .iter()
                    .zip([80u8, 60, 30, 10, 0, 0])
                    .map(|(h, c)| (h.to_string(), c))
                    .collect(),
            ));
        let sky = FreeWidget::new("sky")
            .push(
                row![pixel::moon(0.62, true), pixel::sun_path(0.35, false)]
                    .spacing(24)
                    .align_y(iced::Alignment::Center),
            )
            .push(pixel::day_ruler(21, true));
        let timer = FreeWidget::new("timer 25m").push(
            row![
                pixel::ring(14, Ink::Gold),
                column![
                    free(Role::Nav, "11:02").ink(Ink::Gold),
                    free(Role::Code, "focus").ink(Ink::Subtle)
                ]
                .spacing(4)
            ]
            .spacing(16)
            .align_y(iced::Alignment::Center),
        );
        let power = FreeWidget::new("upower -d")
            .push(
                row![
                    pixel::battery(0.87, Ink::Foam, 4.),
                    free(Role::Nav, "87%").ink(Ink::Foam)
                ]
                .spacing(16)
                .align_y(iced::Alignment::Center),
            )
            .push(pixel::text_bar(0.42, 24, Ink::Foam));
        let net = FreeWidget::new("nload wlan0")
            .push(pixel::mirror(
                vec![0.2, 0.5, 0.9, 0.4, 0.3, 0.6, 0.8, 0.5, 0.2, 0.1, 0.3, 0.7],
                vec![0.1, 0.2, 0.1, 0.3, 0.2, 0.1, 0.2, 0.4, 0.2, 0.1, 0.1, 0.2],
            ))
            .push(pixel::spark(
                vec![0.3, 0.5, 0.4, 0.8, 0.6, 1.0, 0.7, 0.5, 0.6, 0.4],
                true,
            ));
        let todo = FreeWidget::new("vim todo.md")
            .push(pixel::todo("water the basil", self.todo[0], Message::Todo(0)))
            .push(pixel::todo("call the bank", self.todo[1], Message::Todo(1)))
            .push(pixel::todo("ship the kit", self.todo[2], Message::Todo(2)))
            .push(row![free(Role::Body, "~").ink(Ink::Pine), pixel::block_cursor()].spacing(8));
        let glyphs = FreeWidget::new("ls ~/glyphs").push(
            row![
                Glyph::Bell.art(),
                Glyph::ToggleOff.art(),
                Glyph::ToggleOn.art(),
                Glyph::Clipboard.art()
            ]
            .spacing(16)
            .align_y(iced::Alignment::Center),
        );
        let note = FreeWidget::new("cat note").width(260).push(shell::ruled([
            "buy rice".into(),
            "pick up the parcel".into(),
            String::new(),
        ]));
        let grid = column![
            row![
                clock,
                Space::new().width(40),
                uptime,
                Space::new().width(40),
                weather
            ]
            .align_y(iced::Alignment::Start),
            row![sky, Space::new().width(40), timer, Space::new().width(40), power]
                .align_y(iced::Alignment::Start),
            row![
                net,
                Space::new().width(40),
                todo,
                Space::new().width(40),
                glyphs,
                Space::new().width(40),
                note
            ]
            .align_y(iced::Alignment::Start),
        ]
        .spacing(64);
        stack![
            blobs(),
            container(grid).padding(Padding {
                top: 56.,
                left: 64.,
                ..Padding::ZERO
            }),
        ]
        .into()
    }

    fn pixelate_page(&self) -> Element<'_, Message> {
        let card = |i: usize| -> Element<'_, Message> {
            Toast::new("discord")
                .width(280)
                .placeholder_art()
                .title("Kuro")
                .body(["step 16", "step 8", "step 4", "step 2", "sharp"][i])
                .into()
        };
        let frozen = Row::with_children((0..5).map(|i| {
            let phase = if i == 4 {
                Phase::Sharp
            } else {
                Phase::Cells(16 >> i)
            };
            Pixelate::new(card(i), true).freeze(phase).into()
        }))
        .spacing(24)
        .wrap()
        .vertical_spacing(32);
        let live = Row::with_children((0..3).map(|i| {
            Pixelate::new(
                Toast::new("claude")
                    .urgency([Urgency::Normal, Urgency::Needed, Urgency::Done][i])
                    .width(300)
                    .title(format!("toast {}", i + 1))
                    .body("press p to replay"),
                self.shown,
            )
            .index(i)
            .into()
        }))
        .spacing(24);
        Column::with_children([
            label("frozen at each step: 16, 8, 4, 2, sharp").into(),
            frozen.into(),
            label("live, 60ms apart (press p to toggle)").into(),
            live.into(),
        ])
        .spacing(16)
        .into()
    }

    fn pad_page(&self) -> Element<'_, Message> {
        use pad::{Glyph, Icon, Kind, RingInk, Scale};
        let glyphs = Row::with_children(Glyph::ALL.iter().map(|g| pad::glyph(*g, Scale::X1)))
            .spacing(12)
            .align_y(iced::Alignment::Center);
        let big = Row::with_children(
            [
                Glyph::A,
                Glyph::B,
                Glyph::X,
                Glyph::Y,
                Glyph::Lb,
                Glyph::Rt,
                Glyph::DpadUd,
                Glyph::StickR,
            ]
            .iter()
            .map(|g| pad::glyph(*g, Scale::X2)),
        )
        .spacing(16);
        let icons = Row::with_children(Icon::ALL.iter().map(|i| pad::icon(*i, Scale::X1))).spacing(14);
        let icons2 = Row::with_children(Icon::ALL[..14].iter().map(|i| pad::icon(*i, Scale::X2))).spacing(12);
        let icons3 = Row::with_children(
            [
                Icon::Home,
                Icon::Games,
                Icon::Screenshot,
                Icon::Power,
                Icon::Pad,
                Icon::Record,
            ]
            .iter()
            .map(|i| pad::icon(*i, Scale::X3)),
        )
        .spacing(24);
        let rings = |ink| {
            Row::with_children(
                [0., 0.25, 0.5, 0.75, 1.]
                    .into_iter()
                    .map(move |p| pad::hold_ring(p, ink, p == 1.)),
            )
            .spacing(16)
        };
        let ring2 = Row::with_children([
            pad::hold_ring_at(0.5, RingInk::Danger, false, Scale::X2),
            pad::hold_ring_at(1., RingInk::Reboot, true, Scale::X2),
        ])
        .spacing(24);
        let actions = pad::Actions::new()
            .a("play")
            .b("close")
            .x("sort")
            .y("details")
            .tabs("pages")
            .triggers("adjust")
            .menu("options")
            .shell("hold: square menu");
        let sec = |name: &str, body: Element<'static, Message>| -> Element<'static, Message> {
            column![label(name.to_string()), body].spacing(10).into()
        };
        column![
            sec(
                "controller glyphs, 24 and 48",
                column![glyphs, big].spacing(12).into()
            ),
            sec(
                "pad icons, 24, 48 and 72",
                column![icons, icons2, icons3].spacing(12).into()
            ),
            sec(
                "held-a ring: love and gold, 0 to full",
                row![rings(RingInk::Danger), rings(RingInk::Reboot), ring2]
                    .spacing(32)
                    .align_y(iced::Alignment::Center)
                    .into()
            ),
            sec("hints, xbox one", pad::hints(&actions, Kind::One)),
            sec("hints, xbox 360", pad::hints(&actions, Kind::X360)),
        ]
        .spacing(22)
        .into()
    }

    fn pad_focus_page(&self) -> Element<'_, Message> {
        use pad::{Icon, Look, RingInk, Scale};
        let tiles = [
            (Icon::Home, "home"),
            (Icon::Games, "games"),
            (Icon::Apps, "apps"),
            (Icon::Quick, "toggles"),
            (Icon::Media, "media"),
            (Icon::Bell, "alerts"),
            (Icon::Windows, "windows"),
            (Icon::Settings, "settings"),
        ];
        let tile = |i: usize| -> Element<'_, Message> {
            let (icon, name) = tiles[i];
            let id = format!("tile-{i}");
            self.pad
                .item(
                    id.clone(),
                    deco(column![pad::icon(icon, Scale::X2), text(Role::ValueLg, name)].spacing(10))
                        .width(150)
                        .height(150)
                        .padding(16)
                        .under(|r, b| {
                            draw::rect(r, b, Ink::Surface.color());
                            draw::outline(r, b, 2., Ink::InkHairline.color());
                        }),
                )
                .on_a(Message::Said(format!("A on {name}")))
                .into()
        };
        let grid = column![
            Row::with_children((0..4).map(tile)).spacing(20),
            Row::with_children((4..8).map(tile)).spacing(20),
        ]
        .spacing(20);
        let row_item = |id: &str, icon: Icon, name: String, meta: Element<'static, Message>| {
            let row = row![
                pad::icon(icon, Scale::X1),
                text(Role::ValueLg, name).width(Length::Fill),
                meta
            ]
            .spacing(20)
            .align_y(iced::Alignment::Center);
            self.pad
                .item(
                    id.to_string(),
                    container(row)
                        .padding([0, 20])
                        .height(64)
                        .center_y(64)
                        .width(Length::Fill),
                )
                .look(Look::Row)
        };
        let vol = self.volume;
        let reboot = pad::Id::from("reboot");
        let ring: Element<'_, Message> = match self.pad.hold_progress(&reboot) {
            Some(p) => pad::hold_ring(p, RingInk::Reboot, self.pad.hold_done(&reboot)),
            None => pad::hold_ring(0., RingInk::Reboot, false),
        };
        let mut rows = vec![
            row_item(
                "volume",
                Icon::Volume,
                "volume".into(),
                pixel::text_bar(vol / 100., 10, Ink::Foam),
            )
            .on_step(
                Message::Volume((vol - 5.).max(0.)),
                Message::Volume((vol + 5.).min(100.)),
            )
            .into(),
            row_item("reboot", Icon::Reboot, "reboot".into(), ring)
                .hold(true)
                .on_a(Message::Said("rebooting (held A)".into()))
                .into(),
        ];
        for (i, (icon, name)) in [
            (Icon::Wifi, "wi-fi"),
            (Icon::Bluetooth, "bluetooth"),
            (Icon::Gamemode, "game mode"),
            (Icon::Mic, "microphone"),
            (Icon::Screenshot, "screenshot"),
            (Icon::Record, "record a clip"),
            (Icon::Sleep, "sleep"),
            (Icon::Logout, "log out"),
        ]
        .into_iter()
        .enumerate()
        {
            rows.push(
                row_item(&format!("row-{i}"), icon, name.into(), Space::new().into())
                    .on_a(Message::Said(format!("A on {name}")))
                    .on_x(Message::Said(format!("X on {name}")))
                    .into(),
            );
        }
        let list = scroll(Column::with_children(rows).spacing(6).padding([0, 8]))
            .height(Length::Fill)
            .width(460);
        let focused = self
            .pad
            .focused()
            .map(|i| i.to_string())
            .unwrap_or("nothing".into());
        let status = text(Role::Body, format!("focus: {focused} · last: {}", self.said)).ink(Ink::Subtle);
        let hints = pad::hints(
            &pad::Actions::new()
                .a("select")
                .b("back")
                .x("dismiss")
                .y("search")
                .tabs("pages")
                .triggers("adjust"),
            self.pad.kind(),
        );
        column![
            status,
            row![
                container(grid).padding(iced::Padding {
                    left: 40.,
                    ..Default::default()
                }),
                list
            ]
            .spacing(48)
            .height(Length::Fill),
            hints,
        ]
        .spacing(20)
        .into()
    }
}

/// The keyboard as a stand-in pad on the `padfocus` page.
fn key_to_pad(event: keyboard::Event) -> Option<pad::Input> {
    use pad::{Axis, Button, Input};
    let (key, down) = match event {
        keyboard::Event::KeyPressed {
            key, repeat: false, ..
        } => (key, true),
        keyboard::Event::KeyReleased { key, .. } => (key, false),
        _ => return None,
    };
    let button = match key.as_ref() {
        Key::Named(Named::ArrowUp) => Button::Up,
        Key::Named(Named::ArrowDown) => Button::Down,
        Key::Named(Named::ArrowLeft) => Button::Left,
        Key::Named(Named::ArrowRight) => Button::Right,
        Key::Named(Named::Enter) => Button::A,
        Key::Named(Named::Escape) => Button::B,
        Key::Character("x") => Button::X,
        Key::Character("y") => Button::Y,
        Key::Character("q") => Button::LB,
        Key::Character("e") => Button::RB,
        Key::Character("z") => Button::LT,
        Key::Character("c") => Button::RT,
        Key::Character("m") => Button::Menu,
        Key::Character("k") => return Some(Input::Axis(Axis::RightY, if down { 1. } else { 0. })),
        Key::Character("j") => return Some(Input::Axis(Axis::RightY, if down { -1. } else { 0. })),
        _ => return None,
    };
    Some(if down {
        Input::Pressed(button)
    } else {
        Input::Released(button)
    })
}

/// The keyboard standing in for a pad on the `padkeyboard` page: [`key_to_pad`]'s keys, `v` View,
/// `w` `a` `s` `d` the left stick and `i` `l` the right stick (held: full travel).
fn key_to_osk(event: keyboard::Event) -> Option<pad::Input> {
    use pad::{Axis, Button, Input};
    let (key, down) = match &event {
        keyboard::Event::KeyPressed {
            key, repeat: false, ..
        } => (key.clone(), true),
        keyboard::Event::KeyReleased { key, .. } => (key.clone(), false),
        _ => return None,
    };
    let v = |x: f32| if down { x } else { 0. };
    match key.as_ref() {
        Key::Character("v") => Some(if down {
            Input::Pressed(Button::View)
        } else {
            Input::Released(Button::View)
        }),
        Key::Character("w") => Some(Input::Axis(Axis::LeftY, v(-1.))),
        Key::Character("s") => Some(Input::Axis(Axis::LeftY, v(1.))),
        Key::Character("a") => Some(Input::Axis(Axis::LeftX, v(-1.))),
        Key::Character("d") => Some(Input::Axis(Axis::LeftX, v(1.))),
        Key::Character("i") => Some(Input::Axis(Axis::RightX, v(-1.))),
        Key::Character("l") => Some(Input::Axis(Axis::RightX, v(1.))),
        _ => key_to_pad(event),
    }
}

fn on_base<'a>(content: impl Into<Element<'a, Message>>) -> Element<'a, Message> {
    container(content)
        .padding(Padding {
            top: 36.,
            right: 32.,
            bottom: 32.,
            left: 32.,
        })
        .width(Length::Fill)
        .height(Length::Fill)
        .style(|_| container::Style::default().background(Ink::Base.color()))
        .into()
}

fn main() -> iced::Result {
    let args: Vec<String> = std::env::args().collect();
    if args.iter().any(|a| a == "--list-pages") {
        for p in PAGES {
            println!("{p}");
        }
        return Ok(());
    }
    let page = args
        .iter()
        .position(|a| a == "--page")
        .and_then(|i| args.get(i + 1))
        .and_then(|p| PAGES.iter().position(|x| x == p))
        .unwrap_or(0);
    let application = iced::application(move || Gallery::new(page), Gallery::update, Gallery::view)
        .title("haiiro-gallery")
        .subscription(Gallery::subscription)
        .theme(|_: &Gallery| theme())
        .decorations(false)
        .window_size((1280., 800.));
    app(application).run()
}
