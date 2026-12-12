//! F0 route (b): a Satchel stand-in on stock iced 0.14. One column of the current folder
//! (streamed, natural order, watched with inotify), a preview pane (image or highlighted
//! text), drag and drop in and out and the file clipboard through `wl.rs`.
//!
//! Keys: j/k move, l/Enter open folder, h parent, y yank (copy), x cut, p paste.
//! Mouse: press a row and drag it out; drop files anywhere on the window to copy them here.
//! Every Wayland event is also printed on stdout, one line each, for the harness.
mod wl;

use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};

use futures::channel::mpsc;
use iced::widget::{column, container, image, mouse_area, row, scrollable, text, text_editor};
use iced::{Element, Length, Point, Subscription, Task, Theme, keyboard, mouse, window};
use raw_window_handle::{RawDisplayHandle, RawWindowHandle};

use wl::{Wl, WlEvent};

static EVENTS: OnceLock<Mutex<Option<mpsc::UnboundedReceiver<WlEvent>>>> = OnceLock::new();
static TX: OnceLock<mpsc::UnboundedSender<WlEvent>> = OnceLock::new();

fn main() -> iced::Result {
    let (tx, rx) = mpsc::unbounded();
    TX.set(tx).ok();
    EVENTS.set(Mutex::new(Some(rx))).ok();
    iced::application(App::boot, App::update, App::view)
        .title("Satchel spike (route b)")
        .theme(|_: &App| Theme::CatppuccinMocha)
        .subscription(App::subscription)
        .window_size((1100.0, 700.0))
        .run()
}

struct Entry {
    name: String,
    path: PathBuf,
    dir: bool,
}

enum Preview {
    None,
    Image(image::Handle),
    Text(text_editor::Content, String),
    Folder(Vec<String>),
}

struct App {
    cwd: PathBuf,
    entries: Vec<Entry>,
    cursor: usize,
    preview: Preview,
    wl: Option<Wl>,
    /// a press on a row, waiting to see if it becomes a drag
    press: Option<(usize, Point)>,
    pointer: Point,
    drop_hover: Option<(f64, f64)>,
    status: String,
    _watcher: Option<notify::RecommendedWatcher>,
}

#[derive(Debug, Clone)]
enum Message {
    Handles(usize, usize),
    Wl(WlEvent),
    Key(keyboard::Key),
    Press(usize),
    Moved(Point),
    Released,
    Changed,
    Edit(text_editor::Action),
}

const ROW: f32 = 24.0;
const DRAG_THRESHOLD: f32 = 6.0;

impl App {
    fn boot() -> (App, Task<Message>) {
        let cwd = std::env::args().nth(1).map(PathBuf::from).unwrap_or_else(|| std::env::current_dir().unwrap());
        let mut app = App {
            cwd: PathBuf::new(),
            entries: Vec::new(),
            cursor: 0,
            preview: Preview::None,
            wl: None,
            press: None,
            pointer: Point::ORIGIN,
            drop_hover: None,
            status: String::new(),
            _watcher: None,
        };
        app.open(cwd);
        // winit's wl_display and wl_surface, for the data device beside it
        let handles = window::latest().and_then(|id| {
            window::run(id, |w| {
                let d = match w.display_handle().map(|h| h.as_raw()) {
                    Ok(RawDisplayHandle::Wayland(d)) => d.display.as_ptr() as usize,
                    _ => 0,
                };
                let s = match w.window_handle().map(|h| h.as_raw()) {
                    Ok(RawWindowHandle::Wayland(s)) => s.surface.as_ptr() as usize,
                    _ => 0,
                };
                Message::Handles(d, s)
            })
        });
        (app, handles)
    }

    fn open(&mut self, dir: PathBuf) {
        let mut entries: Vec<Entry> = std::fs::read_dir(&dir)
            .map(|rd| {
                rd.filter_map(|e| e.ok())
                    .map(|e| Entry {
                        name: e.file_name().to_string_lossy().into_owned(),
                        dir: e.file_type().map(|t| t.is_dir()).unwrap_or(false),
                        path: e.path(),
                    })
                    .collect()
            })
            .unwrap_or_default();
        entries.sort_by(|a, b| b.dir.cmp(&a.dir).then_with(|| natord::compare(&a.name, &b.name)));
        if dir != self.cwd {
            self.cursor = 0;
            self._watcher = watch(&dir);
        }
        self.cwd = dir;
        self.entries = entries;
        self.cursor = self.cursor.min(self.entries.len().saturating_sub(1));
        self.load_preview();
    }

    fn load_preview(&mut self) {
        self.preview = match self.entries.get(self.cursor) {
            None => Preview::None,
            Some(e) if e.dir => Preview::Folder(
                std::fs::read_dir(&e.path)
                    .map(|rd| rd.filter_map(|e| e.ok()).take(40).map(|e| e.file_name().to_string_lossy().into_owned()).collect())
                    .unwrap_or_default(),
            ),
            Some(e) => {
                let ext = e.path.extension().map(|x| x.to_string_lossy().to_lowercase()).unwrap_or_default();
                if ["png", "jpg", "jpeg", "gif", "webp", "bmp"].contains(&ext.as_str()) {
                    Preview::Image(image::Handle::from_path(&e.path))
                } else {
                    // first 64 KiB only: a preview never reads a whole big file
                    let mut buf = Vec::new();
                    use std::io::Read;
                    let _ = std::fs::File::open(&e.path).and_then(|f| f.take(64 * 1024).read_to_end(&mut buf));
                    match String::from_utf8(buf) {
                        Ok(s) => Preview::Text(text_editor::Content::with_text(&s), if ext.is_empty() { "txt".into() } else { ext }),
                        Err(_) => Preview::None,
                    }
                }
            }
        };
    }

    fn uris(&self, i: usize) -> Vec<String> {
        self.entries.get(i).map(|e| vec![wl::path_to_uri(&e.path)]).unwrap_or_default()
    }

    fn update(&mut self, m: Message) -> Task<Message> {
        match m {
            Message::Handles(d, s) => {
                if d == 0 || s == 0 {
                    self.status = "not on Wayland: no drag and drop".into();
                } else {
                    let tx = TX.get().unwrap().clone();
                    // SAFETY: winit's display and surface live as long as the window.
                    match unsafe { Wl::start(d as *mut _, s as *mut _, tx) } {
                        Ok(w) => self.wl = Some(w),
                        Err(e) => self.status = format!("data device: {e}"),
                    }
                }
            }
            Message::Wl(ev) => {
                println!("wl: {ev:?}");
                match &ev {
                    WlEvent::DragEnter { x, y, .. } | WlEvent::DragMotion { x, y } => self.drop_hover = Some((*x, *y)),
                    WlEvent::DragLeave => self.drop_hover = None,
                    WlEvent::Dropped { uris, action, .. } => {
                        self.drop_hover = None;
                        self.status = format!("dropped {} file(s), action {action}", uris.len());
                        self.transfer(uris, action == "move");
                    }
                    WlEvent::Pasted { cut, uris, from } => {
                        self.status = format!("pasted {} file(s) ({}) from {from}", uris.len(), if *cut { "cut" } else { "copy" });
                        self.transfer(uris, *cut);
                    }
                    WlEvent::DragDone { action } => self.status = format!("drag finished: {}", action.as_deref().unwrap_or("cancelled")),
                    WlEvent::Selection { mimes } => self.status = format!("clipboard: {}", mimes.join(", ")),
                    _ => {}
                }
                std::io::Write::flush(&mut std::io::stdout()).ok();
            }
            Message::Changed => {
                let c = self.cursor;
                self.open(self.cwd.clone());
                self.cursor = c.min(self.entries.len().saturating_sub(1));
            }
            Message::Key(k) => {
                use keyboard::Key::{Character, Named};
                use keyboard::key::Named as N;
                match k.as_ref() {
                    Character("j") | Named(N::ArrowDown) => {
                        self.cursor = (self.cursor + 1).min(self.entries.len().saturating_sub(1));
                        self.load_preview();
                    }
                    Character("k") | Named(N::ArrowUp) => {
                        self.cursor = self.cursor.saturating_sub(1);
                        self.load_preview();
                    }
                    Character("l") | Named(N::Enter) => {
                        if let Some(e) = self.entries.get(self.cursor).filter(|e| e.dir) {
                            let p = e.path.clone();
                            self.open(p);
                        }
                    }
                    Character("h") => {
                        if let Some(p) = self.cwd.parent().map(Path::to_owned) {
                            self.open(p);
                        }
                    }
                    Character(c @ ("y" | "x")) => {
                        if let Some(w) = &self.wl {
                            w.copy(self.uris(self.cursor), c == "x");
                            self.status = format!("{} {}", if c == "x" { "cut" } else { "yanked" }, self.entries[self.cursor].name);
                        }
                    }
                    Character("p") => {
                        if let Some(w) = &self.wl {
                            w.paste(TX.get().unwrap().clone());
                        }
                    }
                    _ => {}
                }
            }
            Message::Press(i) => {
                self.cursor = i;
                self.press = Some((i, self.pointer));
                self.load_preview();
            }
            Message::Moved(p) => {
                self.pointer = p;
                if let Some((i, at)) = self.press {
                    if p.distance(at) > DRAG_THRESHOLD {
                        self.press = None;
                        if let Some(w) = &self.wl {
                            w.start_drag(self.uris(i));
                            self.status = format!("dragging {}", self.entries[i].name);
                            println!("drag started: {}", self.entries[i].name);
                        }
                    }
                }
            }
            Message::Released => self.press = None,
            Message::Edit(a) => {
                // read-only: moves and selections go through, edits don't
                if let Preview::Text(c, _) = &mut self.preview {
                    if !a.is_edit() {
                        c.perform(a);
                    }
                }
            }
        }
        Task::none()
    }

    /// Copies (or moves) dropped or pasted files into the current folder.
    fn transfer(&mut self, uris: &[String], mv: bool) {
        for u in uris {
            let from = PathBuf::from(wl::uri_to_path(u));
            let Some(name) = from.file_name() else { continue };
            let mut to = self.cwd.join(name);
            if to == from {
                continue;
            }
            if to.exists() {
                to = self.cwd.join(format!("{} (1)", name.to_string_lossy()));
            }
            let r = if mv { std::fs::rename(&from, &to) } else { std::fs::copy(&from, &to).map(|_| ()) };
            println!("transfer {} -> {}: {:?}", from.display(), to.display(), r);
        }
        self.open(self.cwd.clone());
    }

    fn subscription(&self) -> Subscription<Message> {
        Subscription::batch([
            Subscription::run(|| EVENTS.get().unwrap().lock().unwrap().take().expect("one subscriber")).map(Message::Wl),
            keyboard::listen().filter_map(|e| match e {
                keyboard::Event::KeyPressed { key, .. } => Some(Message::Key(key)),
                _ => None,
            }),
            iced::event::listen_with(|e, _, _| match e {
                iced::Event::Mouse(mouse::Event::CursorMoved { position }) => Some(Message::Moved(position)),
                iced::Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left)) => Some(Message::Released),
                _ => None,
            }),
            Subscription::run(changes),
        ])
    }

    fn view(&self) -> Element<'_, Message> {
        let rows = self.entries.iter().enumerate().map(|(i, e)| {
            let label = text(format!("{}{}", e.name, if e.dir { "/" } else { "" })).size(15);
            let sel = i == self.cursor;
            mouse_area(
                container(label).width(Length::Fill).height(ROW).padding([3, 8]).style(move |t: &Theme| {
                    let p = t.extended_palette();
                    if sel { container::Style::default().background(p.primary.weak.color).color(p.primary.weak.text) } else { container::Style::default() }
                }),
            )
            .on_press(Message::Press(i))
            .on_release(Message::Released)
            .into()
        });
        let list = scrollable(column(rows)).height(Length::Fill);
        let preview: Element<'_, Message> = match &self.preview {
            Preview::None => text("").into(),
            Preview::Image(h) => image(h.clone()).width(Length::Fill).height(Length::Fill).into(),
            Preview::Text(c, ext) => text_editor(c)
                .on_action(Message::Edit)
                .highlight(ext, iced::highlighter::Theme::Base16Mocha)
                .size(13)
                .height(Length::Fill)
                .into(),
            Preview::Folder(names) => column(names.iter().map(|n| text(n.clone()).size(14).into())).into(),
        };
        let header = text(format!(" {}", self.cwd.display())).size(14);
        let status = text(match self.drop_hover {
            Some((x, y)) => format!(" drop here: copy into {} ({x:.0}, {y:.0})", self.cwd.display()),
            None => format!(" {} entries · {}", self.entries.len(), self.status),
        })
        .size(13);
        column![
            header,
            row![container(list).width(Length::FillPortion(2)), container(preview).width(Length::FillPortion(3)).padding(8)].height(Length::Fill),
            status
        ]
        .spacing(4)
        .into()
    }
}

/// inotify on the folder on screen; every change reloads it (debounce left to F1a).
fn watch(dir: &Path) -> Option<notify::RecommendedWatcher> {
    use notify::Watcher;
    let tx = CHANGES.get_or_init(|| {
        let (tx, rx) = mpsc::unbounded();
        CHANGES_RX.set(Mutex::new(Some(rx))).ok();
        tx
    });
    let tx = tx.clone();
    let mut w = notify::recommended_watcher(move |r: notify::Result<notify::Event>| {
        // reads (our own previews included) are access events: never reload on those
        if r.is_ok_and(|e| !matches!(e.kind, notify::EventKind::Access(_))) {
            let _ = tx.unbounded_send(());
        }
    })
    .ok()?;
    w.watch(dir, notify::RecursiveMode::NonRecursive).ok()?;
    Some(w)
}

static CHANGES: OnceLock<mpsc::UnboundedSender<()>> = OnceLock::new();
static CHANGES_RX: OnceLock<Mutex<Option<mpsc::UnboundedReceiver<()>>>> = OnceLock::new();

fn changes() -> impl futures::Stream<Item = Message> {
    use futures::StreamExt;
    let rx = CHANGES_RX.get().and_then(|m| m.lock().unwrap().take());
    futures::stream::iter(rx).flatten().map(|()| Message::Changed)
}
