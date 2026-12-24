//! A program without a window, for tests: its view is laid out and drawn by the software renderer,
//! events go in, and its tasks run on a runtime of their own, as the toolkit would run them.
#![allow(dead_code)]

#[path = "../../helper/tests/common/pdf.rs"]
pub mod pdf;

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use haiiro_iced::iced::advanced::renderer::{Headless, Style};
use haiiro_iced::iced::advanced::widget::{Operation, operation::Outcome};
use haiiro_iced::iced::futures::channel::mpsc;
use haiiro_iced::iced::futures::{FutureExt, StreamExt};
use haiiro_iced::iced::{
    Color, Element, Event, Point, Renderer, Size, Task, Theme, advanced::clipboard, keyboard, mouse, touch,
    window,
};
use iced_runtime::{Action, UserInterface, task::into_stream, user_interface::Cache};

/// Points the engine at the helper that this build made. Comes before the first file is opened.
pub fn helper() {
    static HELPER: std::sync::Once = std::sync::Once::new();
    HELPER.call_once(|| {
        if std::env::var_os("HECATE_LECTERN_HELPER").is_some() {
            return;
        }
        let test = std::env::current_exe().unwrap();
        let helper = test
            .parent()
            .unwrap()
            .parent()
            .unwrap()
            .join("hecate-lectern-helper");
        assert!(
            helper.is_file(),
            "{} isn't built: cargo build -p hecate-lectern-helper",
            helper.display()
        );
        // SAFETY: before the engine's threads read it
        unsafe { std::env::set_var("HECATE_LECTERN_HELPER", helper) };
    });
}

pub trait Program {
    type Message: Send + 'static;
    fn view(&self) -> Element<'_, Self::Message>;
    fn update(&mut self, message: Self::Message) -> Task<Self::Message>;
}

pub struct Rig<P: Program> {
    pub program: P,
    runtime: tokio::runtime::Runtime,
    renderer: Renderer,
    cache: Option<Cache>,
    size: Size,
    density: f32,
    pub cursor: mouse::Cursor,
    tx: mpsc::UnboundedSender<Action<P::Message>>,
    rx: mpsc::UnboundedReceiver<Action<P::Message>>,
    /// What was put on the clipboard last.
    pub copied: Option<String>,
    pub closed: bool,
}

impl<P: Program> Rig<P> {
    pub fn new(program: P, first: Task<P::Message>, size: Size, density: f32) -> Rig<P> {
        haiiro_iced::fonts::load();
        let font = haiiro_iced::fonts::MONO;
        let renderer = <Renderer as Headless>::new(font, 16.into(), Some("tiny-skia"));
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .build()
            .unwrap();
        let (tx, rx) = mpsc::unbounded();
        let mut rig = Rig {
            program,
            renderer: runtime.block_on(renderer).unwrap(),
            runtime,
            cache: Some(Cache::new()),
            size,
            density,
            cursor: mouse::Cursor::Unavailable,
            tx,
            rx,
            copied: None,
            closed: false,
        };
        rig.run(first);
        rig
    }

    pub fn run(&mut self, task: Task<P::Message>) {
        if let Some(mut stream) = into_stream(task) {
            let tx = self.tx.clone();
            // what waits for nothing (the focus, the cursor) is there by the next turn, however busy
            // the machine is
            let _guard = self.runtime.enter();
            while let Some(next) = stream.next().now_or_never() {
                let Some(action) = next else { return };
                let _ = tx.unbounded_send(action);
            }
            drop(_guard);
            self.runtime.spawn(async move {
                while let Some(action) = stream.next().await {
                    if tx.unbounded_send(action).is_err() {
                        return;
                    }
                }
            });
        }
    }

    pub fn say(&mut self, message: P::Message) {
        let _guard = self.runtime.enter();
        let task = self.program.update(message);
        drop(_guard);
        self.run(task);
    }

    pub fn resize(&mut self, size: Size) {
        self.size = size;
    }

    /// One turn of the loop: these events, then a frame. True when a widget kept one of them.
    pub fn events(&mut self, events: &[Event]) -> bool {
        let mut messages = vec![];
        let mut kept = false;
        {
            let cache = self.cache.take().unwrap();
            let mut ui = UserInterface::build(self.program.view(), self.size, cache, &mut self.renderer);
            let mut clipboard = clipboard::Null;
            for batch in [
                events,
                &[Event::Window(window::Event::RedrawRequested(Instant::now()))],
            ] {
                let (_, statuses) = ui.update(
                    batch,
                    self.cursor,
                    &mut self.renderer,
                    &mut clipboard,
                    &mut messages,
                );
                kept |= statuses.contains(&haiiro_iced::iced::event::Status::Captured);
            }
            self.cache = Some(ui.into_cache());
        }
        for message in messages {
            self.say(message);
        }
        kept
    }

    fn act(&mut self, action: Action<P::Message>) {
        match action {
            Action::Output(message) => self.say(message),
            Action::Clipboard(iced_runtime::clipboard::Action::Write { contents, .. }) => {
                self.copied = Some(contents);
            }
            Action::Widget(operation) => {
                let cache = self.cache.take().unwrap();
                let mut ui = UserInterface::build(self.program.view(), self.size, cache, &mut self.renderer);
                let mut next: Option<Box<dyn Operation>> = Some(operation);
                while let Some(mut operation) = next {
                    ui.operate(&self.renderer, operation.as_mut());
                    next = match operation.finish() {
                        Outcome::Chain(then) => Some(then),
                        _ => None,
                    };
                }
                self.cache = Some(ui.into_cache());
            }
            Action::Exit | Action::Window(iced_runtime::window::Action::Close(_)) => self.closed = true,
            _ => {}
        }
    }

    /// Hands on what the tasks said so far, and draws a frame.
    pub fn turn(&mut self) {
        while let Ok(action) = self.rx.try_recv() {
            self.act(action);
        }
        self.events(&[]);
    }

    #[track_caller]
    pub fn until(&mut self, what: &str, done: impl Fn(&P) -> bool) {
        let end = Instant::now() + Duration::from_secs(20);
        loop {
            self.turn();
            if done(&self.program) {
                return;
            }
            assert!(Instant::now() < end, "still waiting: {what}");
            std::thread::sleep(Duration::from_millis(2));
        }
    }

    /// Turns until the program has ended itself.
    pub fn until_closed(&mut self) {
        let end = Instant::now() + Duration::from_secs(20);
        while !self.closed {
            self.turn();
            assert!(Instant::now() < end, "it is still open");
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    pub fn point(&mut self, x: f32, y: f32) {
        let position = Point::new(x, y);
        self.cursor = mouse::Cursor::Available(position);
        self.events(&[Event::Mouse(mouse::Event::CursorMoved { position })]);
    }

    pub fn press(&mut self, x: f32, y: f32) {
        self.point(x, y);
        self.events(&[Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left))]);
    }

    pub fn release(&mut self) {
        self.events(&[Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left))]);
    }

    pub fn click(&mut self, x: f32, y: f32) {
        self.press(x, y);
        self.release();
    }

    pub fn wheel(&mut self, lines: f32) {
        let delta = mouse::ScrollDelta::Lines { x: 0., y: lines };
        self.events(&[Event::Mouse(mouse::Event::WheelScrolled { delta })]);
    }

    pub fn modifiers(&mut self, modifiers: keyboard::Modifiers) {
        self.events(&[Event::Keyboard(keyboard::Event::ModifiersChanged(modifiers))]);
    }

    /// `d`own, `m`ove or `u`p of a finger.
    pub fn finger(&mut self, id: u64, what: char, x: f32, y: f32) {
        let (id, position) = (touch::Finger(id), Point::new(x, y));
        self.cursor = mouse::Cursor::Available(position);
        self.events(&[Event::Touch(match what {
            'd' => touch::Event::FingerPressed { id, position },
            'm' => touch::Event::FingerMoved { id, position },
            _ => touch::Event::FingerLifted { id, position },
        })]);
    }

    /// The window as RGBA.
    pub fn pixels(&mut self) -> (u32, u32, Vec<u8>) {
        let mut ui = UserInterface::build(
            self.program.view(),
            self.size,
            self.cache.take().unwrap(),
            &mut self.renderer,
        );
        let style = Style {
            text_color: Color::WHITE,
        };
        ui.draw(&mut self.renderer, &Theme::Dark, &style, self.cursor);
        self.cache = Some(ui.into_cache());
        let side = |s: f32| (s * self.density).round() as u32;
        let size = Size::new(side(self.size.width), side(self.size.height));
        let pixels = self.renderer.screenshot(size, self.density, Color::BLACK);
        (size.width, size.height, pixels)
    }

    /// A pixel at a logical point.
    pub fn colour(&mut self, x: f32, y: f32) -> [u8; 3] {
        let (width, _, pixels) = self.pixels();
        let at = ((y * self.density) as u32 * width + (x * self.density) as u32) as usize * 4;
        [pixels[at], pixels[at + 1], pixels[at + 2]]
    }

    /// Saves the window as a picture, when `$LECTERN_SHOTS` names a folder.
    pub fn shot(&mut self, name: &str) {
        let Some(dir) = std::env::var_os("LECTERN_SHOTS").map(PathBuf::from) else {
            return;
        };
        let (width, height, pixels) = self.pixels();
        save(&dir.join(format!("{name}.png")), width, height, &pixels);
    }
}

fn save(path: &Path, width: u32, height: u32, pixels: &[u8]) {
    let file = std::io::BufWriter::new(std::fs::File::create(path).unwrap());
    let mut png = png::Encoder::new(file, width, height);
    png.set_color(png::ColorType::Rgba);
    png.set_depth(png::BitDepth::Eight);
    png.write_header().unwrap().write_image_data(pixels).unwrap();
}
