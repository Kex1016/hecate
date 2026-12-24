//! The viewer widget (plan part 10d, task V2): one file shown by the right path.
//!
//! - **Stills** are decoded by `hecate-preview` off the UI thread (a decode-ahead pool the app
//!   can steer with [`Scry::focus`]) and drawn by iced with zoom, pan, quarter turns, flips, a
//!   background and the haiiro dither view.
//! - **Animated and HDR images, video and audio**, and stills the native decoder can't read,
//!   go to libmpv through `hecate-mpv` (a subsurface under the window, mpv's software renderer
//!   as the fallback). One [`hecate_mpv::Player`] per widget, made the first time it is needed
//!   and reused for every file after.
//!
//! Two modes:
//!
//! - [`Mode::Full`] (the Scry app): a file mpv draws is loaded and played as soon as it is
//!   opened.
//! - [`Mode::Preview`] (Satchel's preview pane, the file chooser): no chrome, and **mpv is never
//!   started until [`Scry::play`]**. Until then a video shows a poster frame (the thumbnail
//!   cache), an audio file its cover and tags, an animated or HDR image its first frame drawn
//!   natively. Opening another file stops playback; the player stays for the next `play`.
//!
//! The widget is an iced component: the app keeps a [`Scry`], routes [`Message`]s to
//! [`Scry::update`], batches [`Scry::subscription`], and puts [`Scry::view`] where it wants
//! the stage, with [`Scry::info`] / [`info::view`] beside it if it shows facts. Keys belong to
//! the app (`hecate-keys`); they call the methods here (`zoom_in`, `rotate_cw`, `toggle_draw`,
//! `play`, ...). Two rules come from `hecate-mpv`'s subsurface:
//!
//! - the window must be transparent, with nothing opaque under the stage (the stage paints its
//!   own background on every path except under mpv's video);
//! - [`host`] must wrap the window's root, so a stage scrolled or switched out of sight
//!   unmaps mpv's surface.
//!
//! Call [`Scry::attach`] once the window is open so mpv can use the subsurface; without it mpv
//! falls back to the software renderer.

pub mod dither;
pub mod font;
pub mod font_helper;
pub mod font_view;
pub mod info;
pub mod media;
pub mod mpv_view;
pub mod pick;

use std::cell::Cell;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};

use haiiro_iced::iced;
use haiiro_iced::tokens::{hex, palette};
use haiiro_iced::{Ink, Role, display, keycap, text};
use hecate_mpv::{Event as MpvEvent, Looping, Player, RawHandles, Value};
use hecate_preview::cache::{Loaded, Prefetcher};
use hecate_preview::decode::Still;
use hecate_preview::exif;
use hecate_preview::mime::MimeDb;
use hecate_preview::thumbs;
use hecate_preview::widget::{self as still, Shown, View};
use iced::futures::channel::mpsc::{UnboundedReceiver, unbounded};
use iced::widget::{column, container, mouse_area, responsive, row, space, stack};
use iced::{Color, Element, Length, Point, Size, Subscription, Task, Vector, mouse, window};

pub use font_view::{FontBackground, LoadedFont};
pub use hecate_preview::widget::Background;
pub use info::{Info, Section, Stream};
pub use media::{AudioMeta, PosterFn};
pub use mpv_view::MpvView;
pub use pick::{Draw, Kind, Pick};

/// Where the widget is used.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    /// The viewer app: mpv files play when opened.
    Full,
    /// An embedded preview: mpv only on [`Scry::play`].
    Preview,
}

/// How a [`Scry`] behaves.
#[derive(Clone)]
pub struct Options {
    pub mode: Mode,
    /// Decode threads for stills.
    pub workers: usize,
    /// Bytes of decoded stills kept around.
    pub budget: usize,
    /// Decode stills to fit this box (pixels); `None` decodes them at full size.
    pub fit: Option<(u32, u32)>,
    /// Wheel zoom, drag pan and double-click fit/1:1 on the stage.
    pub mouse: bool,
    /// The background behind stills (and, as mpv's own, behind what it draws).
    pub background: Background,
    /// What the stage says a key does when mpv isn't playing yet in preview mode, as
    /// `(key, words)`: `("p", "plays")`. `None` says nothing.
    pub play_hint: Option<(String, String)>,
    /// mpv's options; Scry adds `keep-open`, `image-display-duration` and the background.
    pub mpv: hecate_mpv::Options,
    /// Makes a video's poster on a thumbnail cache miss. Defaults to `ffmpegthumbnailer` when
    /// it is installed; `None` shows a poster only when the cache has one.
    pub poster: Option<PosterFn>,
    /// The freedesktop thumbnail cache (`~/.cache/thumbnails`).
    pub thumbnails: PathBuf,
}

impl Options {
    /// The viewer app.
    pub fn full() -> Self {
        Options {
            mode: Mode::Full,
            workers: 2,
            budget: 768 << 20,
            fit: None,
            mouse: true,
            background: Background::Haiiro,
            play_hint: None,
            mpv: hecate_mpv::Options::default(),
            poster: media::ffmpegthumbnailer(),
            thumbnails: thumbs::cache_root(),
        }
    }

    /// A preview pane: stills decoded at most 2560x1600, no mouse zoom (the wheel scrolls
    /// the pane around it), "p plays".
    pub fn preview() -> Self {
        Options {
            mode: Mode::Preview,
            workers: 2,
            budget: 192 << 20,
            fit: Some((2560, 1600)),
            mouse: false,
            play_hint: Some(("p".into(), "plays".into())),
            ..Options::full()
        }
    }
}

/// Where playback is (observed from mpv).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Playback {
    pub paused: bool,
    pub position: Option<f64>,
    pub duration: Option<f64>,
    pub eof: bool,
}

/// The widget's messages. Apps route them back to [`Scry::update`]; [`Message::Mpv`] carries
/// every event of the player, for an app that wants more of them than Scry keeps.
#[derive(Debug, Clone)]
pub enum Message {
    Handles(Option<RawHandles>),
    Picked(u64, Arc<Pick>),
    Decoded(PathBuf),
    Meta(u64, Arc<Meta>),
    Poster(u64, Option<Arc<Shown>>),
    Derived(u64, (bool, bool, bool), Arc<Shown>),
    Font(u64, Arc<Result<LoadedFont, String>>),
    /// A font's pictures, by file and by the job that drew them.
    Drawn(u64, u64, Arc<font_view::FontShot>),
    /// The wheel over every glyph of a font: pages.
    GlyphWheel(i32),
    Mpv(MpvEvent),
    StillView(View),
    Pointer(Point),
    Press,
    Release,
    Wheel(mouse::ScrollDelta),
    DoubleClick,
}

/// Slow facts about a file, read off the UI thread.
#[derive(Debug, Clone, Default)]
pub struct Meta {
    pub bytes: Option<u64>,
    pub modified: Option<std::time::SystemTime>,
    pub type_name: Option<String>,
    pub exif: Option<exif::Summary>,
    pub audio: Option<Arc<AudioMeta>>,
    /// An audio file's cover (embedded or beside it).
    pub cover: Option<Arc<Shown>>,
}

struct Current {
    path: PathBuf,
    generation: u64,
    pick: Option<Arc<Pick>>,
    /// `m`: the person's choice of path for this file.
    forced: Option<Draw>,
    /// Decoded natively (a still, or the first frame of an animation).
    still: Option<Arc<Shown>>,
    still_failed: Option<String>,
    /// `still` with flips and the dither applied; `None` while that is being made.
    derived: Option<Arc<Shown>>,
    derived_key: (bool, bool, bool),
    flips: (bool, bool),
    /// A video's poster or an audio file's cover.
    poster: Option<Arc<Shown>>,
    poster_done: bool,
    meta: Option<Arc<Meta>>,
    /// Loaded in mpv.
    loaded: bool,
    mpv_failed: Option<String>,
    /// A font file, once read, or why it can't be.
    font: Option<Arc<Result<LoadedFont, String>>>,
    shot: Option<Arc<font_view::FontShot>>,
}

/// The viewer widget's state. See the module documentation.
pub struct Scry {
    id: u64,
    opts: Options,
    db: Arc<MimeDb>,
    prefetch: Arc<Prefetcher<Shown>>,
    handles: Option<RawHandles>,
    /// [`Scry::attach`] asked for the window's handles and they haven't come yet: a load
    /// waits for them, so mpv gets the subsurface rather than the software route.
    attaching: bool,
    load_waiting: bool,
    player: Option<Player>,
    player_error: Option<String>,
    generation: u64,
    cur: Option<Current>,
    view: View,
    /// Covers are drawn fit, on the night sky.
    cover_view: View,
    mview: MpvView,
    mpv_applied: Option<MpvView>,
    dither: bool,
    stage: Cell<Size>,
    pointer: Point,
    drag: Option<Point>,
    playback: Playback,
    stream: Stream,
    /// The size, line, page and paper fonts are shown with.
    fonts: font_view::FontSettings,
}

fn decoded_receivers() -> &'static Mutex<HashMap<u64, UnboundedReceiver<PathBuf>>> {
    static R: OnceLock<Mutex<HashMap<u64, UnboundedReceiver<PathBuf>>>> = OnceLock::new();
    R.get_or_init(Default::default)
}

fn shared_db() -> Arc<MimeDb> {
    static DB: OnceLock<Arc<MimeDb>> = OnceLock::new();
    DB.get_or_init(|| Arc::new(MimeDb::load())).clone()
}

/// Run `f` on a thread of its own; `None` if it panicked.
fn blocking<T: Send + 'static>(f: impl FnOnce() -> T + Send + 'static) -> impl Future<Output = Option<T>> {
    let (tx, rx) = iced::futures::channel::oneshot::channel();
    let spawned = std::thread::Builder::new()
        .name("scry-io".into())
        .spawn(move || {
            let _ = tx.send(f());
        })
        .is_ok();
    async move { if spawned { rx.await.ok() } else { None } }
}

impl Drop for Scry {
    fn drop(&mut self) {
        decoded_receivers().lock().unwrap().remove(&self.id);
    }
}

impl Scry {
    pub fn new(opts: Options) -> Self {
        Self::with_mime_db(opts, shared_db())
    }

    /// With a mime database the app already has (Satchel's).
    pub fn with_mime_db(opts: Options, db: Arc<MimeDb>) -> Self {
        use std::sync::atomic::{AtomicU64, Ordering};
        static NEXT: AtomicU64 = AtomicU64::new(1);
        let id = NEXT.fetch_add(1, Ordering::Relaxed);
        let (tx, rx) = unbounded::<PathBuf>();
        decoded_receivers().lock().unwrap().insert(id, rx);
        let prefetch = Arc::new(still::prefetcher(opts.workers, opts.budget, opts.fit, move |p| {
            let _ = tx.unbounded_send(p.to_path_buf());
        }));
        let mut view = View::default();
        view.background = opts.background;
        let fonts = font_view::FontSettings::new(opts.mode);
        Scry {
            id,
            opts,
            db,
            prefetch,
            handles: None,
            attaching: false,
            load_waiting: false,
            player: None,
            player_error: None,
            generation: 0,
            cur: None,
            view,
            cover_view: View::default(),
            mview: MpvView::default(),
            mpv_applied: None,
            dither: false,
            stage: Cell::new(Size::ZERO),
            pointer: Point::ORIGIN,
            drag: None,
            playback: Playback::default(),
            stream: Stream::default(),
            fonts,
        }
    }

    /// The window is not up yet and [`Scry::attach`] will follow: a load before it waits for
    /// the handles too, rather than settle on the software route for the window's life.
    pub fn will_attach(&mut self) {
        self.attaching = true;
    }

    /// Get the window's Wayland handles, so mpv can draw on a subsurface of it.
    pub fn attach(&mut self, window: window::Id) -> Task<Message> {
        self.attaching = true;
        window::run(window, |w| hecate_mpv::raw_handles(w)).map(Message::Handles)
    }

    pub fn mode(&self) -> Mode {
        self.opts.mode
    }

    pub fn options(&self) -> &Options {
        &self.opts
    }

    /// The decode-ahead pool, for an app that lists a folder (the gallery).
    pub fn prefetcher(&self) -> &Arc<Prefetcher<Shown>> {
        &self.prefetch
    }

    /// Decode the files around `list[current]` ahead (the gallery's neighbours).
    pub fn focus(&self, list: &[PathBuf], current: usize) {
        self.prefetch.focus(list, current, 3, 2);
    }

    /// The file on show.
    pub fn path(&self) -> Option<&Path> {
        self.cur.as_ref().map(|c| c.path.as_path())
    }

    pub fn kind(&self) -> Option<Kind> {
        self.cur.as_ref()?.pick.as_ref().map(|p| p.kind)
    }

    /// The path drawing the file now.
    pub fn draw(&self) -> Option<Draw> {
        let c = self.cur.as_ref()?;
        let p = c.pick.as_ref()?;
        Some(effective(c, p))
    }

    /// The player, once one was made.
    pub fn player(&self) -> Option<&Player> {
        self.player.as_ref()
    }

    /// Whether mpv has the current file.
    pub fn is_playing(&self) -> bool {
        self.cur.as_ref().is_some_and(|c| c.loaded)
    }

    /// Whether the stage shows the file (a still, a poster or cover, or mpv has it), rather than
    /// the bare background while it loads.
    pub fn ready(&self) -> bool {
        let Some(c) = &self.cur else { return false };
        if c.loaded || c.mpv_failed.is_some() || c.still_failed.is_some() {
            return true;
        }
        if let Some(f) = &c.font {
            return f.is_err() || c.shot.is_some();
        }
        let Some(pick) = &c.pick else {
            return c.still.is_some();
        };
        match (effective(c, pick), pick.kind) {
            (_, Kind::Audio) => c.meta.is_some(),
            (_, Kind::Font) => false,
            (Draw::Native, _) => c.derived.is_some(),
            (Draw::Mpv, Kind::Video) => c.poster_done,
            (Draw::Mpv, _) => c.still.is_some() || !pick.native_possible(),
        }
    }

    pub fn playback(&self) -> &Playback {
        &self.playback
    }

    pub fn still_view(&self) -> &View {
        &self.view
    }

    pub fn mpv_view(&self) -> &MpvView {
        &self.mview
    }

    pub fn dither(&self) -> bool {
        self.dither
    }

    /// Show `path`. Stops whatever mpv plays; in [`Mode::Full`] a file mpv draws starts playing
    /// once picked.
    pub fn open(&mut self, path: impl Into<PathBuf>) -> Task<Message> {
        let path = path.into();
        self.generation += 1;
        let generation = self.generation;
        if self.cur.as_ref().is_some_and(|c| c.loaded)
            && let Some(p) = &self.player
        {
            let _ = p.stop();
        }
        self.load_waiting = false;
        self.view.reset();
        self.mview = MpvView::default();
        self.playback = Playback::default();
        self.stream = Stream::default();
        self.drag = None;
        let mut cur = Current {
            path: path.clone(),
            generation,
            pick: None,
            forced: None,
            still: None,
            still_failed: None,
            derived: None,
            derived_key: (false, false, false),
            flips: (false, false),
            poster: None,
            poster_done: false,
            meta: None,
            loaded: false,
            mpv_failed: None,
            font: None,
            shot: None,
        };
        self.fonts.page = 0;
        // A still the gallery decoded ahead shows in this frame (asked for by name: picking
        // confirms it a few milliseconds later).
        if hecate_preview::decode::Format::from_name(&path).is_some_and(|f| f.native())
            && let Loaded::Ready(s) = self.prefetch.get(&path)
        {
            cur.derived = Some(s.clone());
            cur.still = Some(s);
        }
        // the helper of the font left behind stops
        self.fonts.reading = None;
        self.cur = Some(cur);
        let db = self.db.clone();
        Task::perform(blocking(move || pick::pick(&path, &db)), move |p| {
            Message::Picked(
                generation,
                Arc::new(p.unwrap_or_else(|| Pick {
                    mime: hecate_preview::mime::Mime::new("application/octet-stream"),
                    kind: Kind::Other,
                    probe: None,
                    draw: Draw::Mpv,
                })),
            )
        })
    }

    pub fn update(&mut self, msg: Message) -> Task<Message> {
        match msg {
            Message::Handles(h) => {
                self.handles = h;
                self.attaching = false;
                if std::mem::take(&mut self.load_waiting) && self.cur.as_ref().is_some_and(|c| !c.loaded) {
                    return self.load_in_mpv();
                }
                Task::none()
            }
            Message::Picked(generation, pick) => self.picked(generation, pick),
            Message::Decoded(path) => self.decoded(&path),
            Message::Meta(generation, meta) => {
                let Some(c) = self.current_mut(generation) else {
                    return Task::none();
                };
                if c.pick.as_ref().is_some_and(|p| p.kind == Kind::Audio) {
                    c.poster = meta.cover.clone();
                    c.poster_done = true;
                }
                c.meta = Some(meta);
                Task::none()
            }
            Message::Poster(generation, shown) => {
                if let Some(c) = self.current_mut(generation) {
                    c.poster = shown;
                    c.poster_done = true;
                }
                Task::none()
            }
            Message::Derived(generation, key, shown) => {
                if let Some(c) = self.current_mut(generation)
                    && c.derived_key == key
                {
                    c.derived = Some(shown);
                }
                Task::none()
            }
            Message::Font(generation, font) => {
                let Some(c) = self.current_mut(generation) else {
                    return Task::none();
                };
                c.font = Some(font);
                self.draw_font()
            }
            Message::Drawn(generation, serial, shot) => {
                if serial == self.fonts.serial
                    && let Some(c) = self.current_mut(generation)
                {
                    c.shot = Some(shot);
                }
                Task::none()
            }
            Message::GlyphWheel(by) => self.glyph_page(by),
            Message::Mpv(e) => {
                self.mpv_event(e);
                Task::none()
            }
            Message::StillView(v) => {
                self.view = v;
                Task::none()
            }
            Message::Pointer(p) => {
                if let Some(last) = self.drag {
                    let (video, bounds, enlarge) = self.mpv_geometry();
                    self.mview.pan_by(p - last, video, bounds, enlarge);
                    self.drag = Some(p);
                    self.apply_mpv();
                }
                self.pointer = p;
                Task::none()
            }
            Message::Press => {
                self.drag = Some(self.pointer);
                Task::none()
            }
            Message::Release => {
                self.drag = None;
                Task::none()
            }
            Message::Wheel(delta) => {
                let lines = match delta {
                    mouse::ScrollDelta::Lines { y, .. } => y,
                    mouse::ScrollDelta::Pixels { y, .. } => y / 40.0,
                };
                if lines != 0.0 {
                    let (video, bounds, enlarge) = self.mpv_geometry();
                    let at = Vector::new(
                        self.pointer.x - bounds.width / 2.0,
                        self.pointer.y - bounds.height / 2.0,
                    );
                    self.mview
                        .zoom_about(1.1f64.powf(lines as f64), at, video, bounds, enlarge);
                    self.apply_mpv();
                }
                Task::none()
            }
            Message::DoubleClick => {
                let (video, bounds, enlarge) = self.mpv_geometry();
                self.mview.toggle_fit(video, bounds, enlarge);
                self.apply_mpv();
                Task::none()
            }
        }
    }

    fn current_mut(&mut self, generation: u64) -> Option<&mut Current> {
        self.cur.as_mut().filter(|c| c.generation == generation)
    }

    fn picked(&mut self, generation: u64, pick: Arc<Pick>) -> Task<Message> {
        let mode = self.opts.mode;
        let Some(c) = self.current_mut(generation) else {
            return Task::none();
        };
        c.pick = Some(pick.clone());
        let path = c.path.clone();
        let mut tasks = vec![self.meta_task(generation, &path, &pick)];
        if pick.kind == Kind::Font {
            tasks.push(font_view::load_task(generation, &path, &mut self.fonts));
            return Task::batch(tasks);
        }
        let draw = pick.draw;
        // The native decode: the still itself, or (in preview) the first frame of what mpv
        // would draw.
        let wants_native = draw == Draw::Native || (mode == Mode::Preview && pick.native_possible());
        if wants_native {
            tasks.push(self.request_still());
        }
        match (draw, mode) {
            (Draw::Mpv, Mode::Full) => tasks.push(self.load_in_mpv()),
            (Draw::Mpv, Mode::Preview) if pick.kind == Kind::Video => {
                tasks.push(self.poster_task(generation, &path));
            }
            _ => {}
        }
        Task::batch(tasks)
    }

    fn request_still(&mut self) -> Task<Message> {
        let Some(c) = self.cur.as_mut() else {
            return Task::none();
        };
        match self.prefetch.get(&c.path) {
            Loaded::Ready(s) => c.still = Some(s),
            Loaded::Failed(e) => c.still_failed = Some(e.to_string()),
            Loaded::Pending => {}
        }
        self.derive()
    }

    fn decoded(&mut self, path: &Path) -> Task<Message> {
        let mode = self.opts.mode;
        let Some(c) = self.cur.as_mut().filter(|c| c.path == path) else {
            return Task::none();
        };
        match self.prefetch.get(path) {
            Loaded::Ready(s) => {
                c.still = Some(s);
                self.derive()
            }
            Loaded::Failed(e) => {
                c.still_failed = Some(e.to_string());
                // The native decoder can't read it: mpv's demuxers are the fallback.
                let native = c.pick.as_ref().is_some_and(|p| effective(c, p) == Draw::Native);
                if native && mode == Mode::Full {
                    self.load_in_mpv()
                } else {
                    Task::none()
                }
            }
            Loaded::Pending => Task::none(),
        }
    }

    fn meta_task(&self, generation: u64, path: &Path, pick: &Pick) -> Task<Message> {
        let path = path.to_path_buf();
        let db = self.db.clone();
        let (kind, mime) = (pick.kind, pick.mime.clone());
        let task = blocking(move || {
            let md = std::fs::metadata(&path).ok();
            let mut m = Meta {
                bytes: md.as_ref().map(|m| m.len()),
                modified: md.and_then(|m| m.modified().ok()),
                type_name: db.comment(&mime, None),
                ..Meta::default()
            };
            if kind.is_image() {
                m.exif = exif::read(&path);
            }
            if kind == Kind::Audio {
                let audio = media::audio_meta(&path);
                m.cover = media::cover_still(&path, audio.as_ref(), 1024).map(|s| Arc::new(Shown::new(s)));
                m.audio = audio.map(Arc::new);
            }
            Arc::new(m)
        });
        Task::perform(task, move |m| Message::Meta(generation, m.unwrap_or_default()))
    }

    fn poster_task(&self, generation: u64, path: &Path) -> Task<Message> {
        let path = path.to_path_buf();
        let root = self.opts.thumbnails.clone();
        let render = self.opts.poster.clone();
        Task::perform(
            blocking(move || {
                media::poster(&root, thumbs::Size::XLarge, &path, render.as_ref())
                    .map(|s| Arc::new(Shown::new(s)))
            }),
            move |s| Message::Poster(generation, s.flatten()),
        )
    }

    /// Rebuild what is shown from the decoded still: flips, then the dither, on a thread.
    fn derive(&mut self) -> Task<Message> {
        let dither = self.dither;
        let Some(c) = self.cur.as_mut() else {
            return Task::none();
        };
        let Some(still) = c.still.clone() else {
            return Task::none();
        };
        let key = (c.flips.0, c.flips.1, dither);
        if key == (false, false, false) {
            c.derived_key = key;
            c.derived = Some(still);
            return Task::none();
        }
        if c.derived_key == key && c.derived.is_some() {
            return Task::none();
        }
        c.derived_key = key;
        c.derived = None;
        let generation = c.generation;
        Task::perform(blocking(move || derive_still(&still, key)), move |s| match s {
            Some(s) => Message::Derived(generation, key, Arc::new(s)),
            None => Message::Derived(generation, (true, true, true), still_placeholder()),
        })
    }

    fn ensure_player(&mut self) -> Option<Player> {
        if self.player.is_none() && self.player_error.is_none() {
            let mut opts = self.opts.mpv.clone();
            for (k, v) in [
                ("keep-open", "yes"),
                ("image-display-duration", "inf"),
                ("input-default-bindings", "no"),
            ] {
                if !opts.mpv.iter().any(|(o, _)| o == k) {
                    opts.mpv.push((k.into(), v.into()));
                }
            }
            match Player::new(self.handles, &opts) {
                Ok(p) => {
                    for (name, f) in OBSERVED {
                        let _ = p.mpv().observe(name, *f);
                    }
                    self.player = Some(p);
                    self.mpv_applied = None;
                    self.apply_background();
                }
                Err(e) => {
                    tracing::warn!("scry: no player: {e}");
                    self.player_error = Some(e.to_string());
                }
            }
        }
        self.player.clone()
    }

    fn load_in_mpv(&mut self) -> Task<Message> {
        let Some(kind) = self.kind() else {
            return Task::none();
        };
        if self.player.is_none() && self.attaching {
            self.load_waiting = true;
            return Task::none();
        }
        let Some(player) = self.ensure_player() else {
            return Task::none();
        };
        let Some(c) = self.cur.as_mut() else {
            return Task::none();
        };
        let looping = if kind == Kind::Animated {
            Looping::Reopen
        } else {
            Looping::Off
        };
        let unscaled = if kind.is_image() { "downscale-big" } else { "no" };
        let _ = player.mpv().set_property("video-unscaled", unscaled);
        match player.load_looping(&c.path, looping) {
            Ok(()) => {
                c.loaded = true;
                c.mpv_failed = None;
                let _ = player.set_paused(false);
            }
            Err(e) => c.mpv_failed = Some(e.to_string()),
        }
        // mpv keeps these across files: set them all for the new one.
        self.mpv_applied = None;
        self.apply_mpv();
        Task::none()
    }

    /// Play the current file in mpv (preview's `p`): a video, an audio file, an animation, or
    /// a still the native decoder couldn't read. A still drawn natively stays as it is.
    pub fn play(&mut self) -> Task<Message> {
        let Some(c) = self.cur.as_ref() else {
            return Task::none();
        };
        let Some(pick) = c.pick.clone() else {
            return Task::none();
        };
        if c.loaded {
            if let Some(p) = &self.player {
                let _ = p.set_paused(false);
            }
            return Task::none();
        }
        let native_ok = c.still_failed.is_none();
        if effective(c, &pick) == Draw::Native && native_ok {
            return Task::none();
        }
        self.load_in_mpv()
    }

    /// Stop mpv and go back to the poster (preview), keeping the player for the next file.
    pub fn stop(&mut self) {
        if let Some(c) = self.cur.as_mut()
            && c.loaded
        {
            c.loaded = false;
            if let Some(p) = &self.player {
                let _ = p.stop();
            }
        }
        self.playback = Playback::default();
        self.stream = Stream::default();
    }

    pub fn toggle_pause(&mut self) {
        if self.is_playing()
            && let Some(p) = &self.player
        {
            let _ = p.toggle_pause();
        }
    }

    /// Seek by `seconds` (relative) or to `seconds` (absolute).
    pub fn seek(&mut self, seconds: f64, absolute: bool) {
        if self.is_playing()
            && let Some(p) = &self.player
        {
            let _ = p.seek(seconds, absolute);
        }
    }

    /// `m`: draw this file the other way (native or mpv), where both can.
    pub fn toggle_draw(&mut self) -> Task<Message> {
        let mode = self.opts.mode;
        let Some(c) = self.cur.as_mut() else {
            return Task::none();
        };
        let Some(pick) = c.pick.clone() else {
            return Task::none();
        };
        if pick.kind == Kind::Font {
            return Task::none();
        }
        let now = effective(c, &pick);
        let next = now.other();
        if (next == Draw::Native && !pick.native_possible()) || (next == Draw::Mpv && !pick.mpv_possible()) {
            return Task::none();
        }
        c.forced = Some(next);
        match next {
            Draw::Native => {
                self.stop();
                self.request_still()
            }
            Draw::Mpv => {
                if mode == Mode::Full {
                    self.load_in_mpv()
                } else {
                    // Preview: on the mpv path, but still only on `play`.
                    Task::none()
                }
            }
        }
    }

    fn on_mpv(&self) -> bool {
        self.cur.as_ref().is_some_and(|c| c.loaded) && self.kind() != Some(Kind::Audio)
    }

    pub fn zoom_in(&mut self) {
        if self.on_mpv() {
            let (v, b, e) = self.mpv_geometry();
            self.mview.zoom_in(v, b, e);
            self.apply_mpv();
        } else {
            self.view.zoom_in();
        }
    }

    pub fn zoom_out(&mut self) {
        if self.on_mpv() {
            let (v, b, e) = self.mpv_geometry();
            self.mview.zoom_out(v, b, e);
            self.apply_mpv();
        } else {
            self.view.zoom_out();
        }
    }

    pub fn fit(&mut self) {
        if self.on_mpv() {
            self.mview.fit();
            self.apply_mpv();
        } else {
            self.view.fit();
        }
    }

    /// 1:1: one image pixel per logical pixel.
    pub fn actual_size(&mut self) {
        if self.on_mpv() {
            let (v, b, e) = self.mpv_geometry();
            self.mview.actual_size(v, b, e);
            self.apply_mpv();
        } else {
            self.view.actual_size();
        }
    }

    pub fn toggle_fit(&mut self) {
        if self.on_mpv() {
            let (v, b, e) = self.mpv_geometry();
            self.mview.toggle_fit(v, b, e);
            self.apply_mpv();
        } else {
            self.view.toggle_fit();
        }
    }

    /// Move the picture by `by` logical pixels.
    pub fn pan(&mut self, by: Vector) {
        if self.on_mpv() {
            let (v, b, e) = self.mpv_geometry();
            self.mview.pan_by(by, v, b, e);
            self.apply_mpv();
        } else {
            self.view.pan(by);
        }
    }

    pub fn rotate_cw(&mut self) {
        self.view.rotate_cw();
        self.mview.rotate_cw();
        self.apply_mpv();
    }

    pub fn rotate_ccw(&mut self) {
        self.view.rotate_ccw();
        self.mview.rotate_ccw();
        self.apply_mpv();
    }

    /// Mirror left to right (`horizontal`) or top to bottom.
    pub fn flip(&mut self, horizontal: bool) -> Task<Message> {
        if horizontal {
            self.mview.flip_h = !self.mview.flip_h;
        } else {
            self.mview.flip_v = !self.mview.flip_v;
        }
        self.apply_mpv();
        if let Some(c) = self.cur.as_mut() {
            c.flips = (self.mview.flip_h, self.mview.flip_v);
        }
        self.derive()
    }

    /// Black, checker, haiiro, in turn.
    pub fn cycle_background(&mut self) {
        self.set_background(self.view.background.next());
    }

    pub fn set_background(&mut self, b: Background) {
        self.view.background = b;
        self.opts.background = b;
        self.apply_background();
    }

    /// The haiiro dither view (stills drawn natively).
    pub fn set_dither(&mut self, on: bool) -> Task<Message> {
        self.dither = on;
        self.derive()
    }

    fn apply_background(&self) {
        let Some(p) = &self.player else { return };
        let (kind, color) = match self.view.background {
            Background::Black => ("color", "#000000".to_string()),
            Background::Haiiro => ("color", format!("#{:06x}", palette::BASE)),
            Background::Checker => ("tiles", format!("#{:06x}", palette::BASE)),
        };
        let _ = p.mpv().set_property("background-color", color.as_str());
        let _ = p.mpv().set_property("background", kind);
    }

    /// The picture's size in mpv (display size, before rotation), the stage's size, and
    /// whether mpv enlarges it to fit.
    fn mpv_geometry(&self) -> (Size, Size, bool) {
        let w = self.stream.width.unwrap_or(0) as f32;
        let h = self.stream.height.unwrap_or(0) as f32;
        let enlarge = !self.kind().is_some_and(Kind::is_image);
        (Size::new(w, h), self.stage.get(), enlarge)
    }

    fn apply_mpv(&mut self) {
        let Some(p) = &self.player else { return };
        if !self.cur.as_ref().is_some_and(|c| c.loaded) {
            return;
        }
        let new = self.mview;
        let old = self.mpv_applied;
        let changed = |f: &dyn Fn(&MpvView) -> String| old.as_ref().is_none_or(|o| f(o) != f(&new));
        let mpv = p.mpv();
        if changed(&|v| v.zoom.to_string()) {
            let _ = mpv.set_property("video-zoom", new.zoom);
        }
        if changed(&|v| v.pan.0.to_string()) {
            let _ = mpv.set_property("video-pan-x", new.pan.0);
        }
        if changed(&|v| v.pan.1.to_string()) {
            let _ = mpv.set_property("video-pan-y", new.pan.1);
        }
        if changed(&|v| v.turns.to_string()) {
            let _ = p.set_rotation(new.degrees());
        }
        if changed(&|v| v.filters()) {
            let _ = mpv.set_property("vf", new.filters());
        }
        self.mpv_applied = Some(new);
    }

    fn mpv_event(&mut self, e: MpvEvent) {
        match e {
            MpvEvent::Property(name, v) => {
                let int = || match &v {
                    Value::Int(i) => Some(*i),
                    Value::Double(d) => Some(*d as i64),
                    _ => None,
                };
                let float = || match &v {
                    Value::Double(d) => Some(*d),
                    Value::Int(i) => Some(*i as f64),
                    _ => None,
                };
                let string = || match &v {
                    Value::String(s) if !s.is_empty() => Some(s.clone()),
                    _ => None,
                };
                let s = &mut self.stream;
                match name.as_str() {
                    "pause" => self.playback.paused = matches!(v, Value::Flag(true)),
                    "time-pos" => self.playback.position = float(),
                    "duration" => {
                        self.playback.duration = float();
                        s.duration = float();
                    }
                    "eof-reached" => self.playback.eof = matches!(v, Value::Flag(true)),
                    "video-params/dw" => s.width = int(),
                    "video-params/dh" => s.height = int(),
                    "video-format" => s.video_codec = string(),
                    "container-fps" => s.fps = float(),
                    "hwdec-current" => s.hwdec = string(),
                    "audio-codec-name" => s.audio_codec = string(),
                    "audio-params/samplerate" => s.sample_rate = int(),
                    "audio-params/channel-count" => s.channels = int(),
                    _ => {}
                }
            }
            MpvEvent::EndFile(hecate_mpv::EndReason::Error(code)) => {
                if let Some(c) = self.cur.as_mut()
                    && c.loaded
                {
                    c.mpv_failed = Some(format!("mpv couldn't play this ({code})"));
                    c.loaded = false;
                }
            }
            _ => {}
        }
    }

    /// The facts about the file on show.
    pub fn info(&self) -> Info {
        let Some(c) = &self.cur else {
            return Info::default();
        };
        let pick = c.pick.as_deref();
        let meta = c.meta.as_deref();
        let kind = pick.map(|p| p.kind);
        let on_mpv = c.loaded;
        let pixels = c
            .still
            .as_ref()
            .map(|s| s.source_size)
            .or_else(|| {
                let p = pick?.probe.as_ref()?;
                let (w, h) = p.size?;
                // EXIF turns swap the sides.
                let o = meta.and_then(|m| m.exif.as_ref()).map_or(1, |e| e.orientation);
                Some(if (5..=8).contains(&o) { (h, w) } else { (w, h) })
            })
            .filter(|_| kind.is_some_and(Kind::is_image));
        let shown = if on_mpv && kind != Some(Kind::Audio) {
            let (v, b, e) = self.mpv_geometry();
            (v.width > 0.0).then(|| shown_words(self.mview.zoom == 0.0, self.mview.scale(v, b, e)))
        } else if c.still.is_some() && kind.is_some_and(Kind::is_image) {
            Some(shown_words(self.view.scale.is_none(), self.view.current_scale()))
        } else {
            None
        };
        Info {
            path: c.path.clone(),
            mime: pick.map(|p| p.mime.as_str().to_owned()).unwrap_or_default(),
            type_name: meta.and_then(|m| m.type_name.clone()),
            bytes: meta.and_then(|m| m.bytes),
            modified: meta.and_then(|m| m.modified),
            kind,
            // What draws it now: mpv once it has the file; else the native still, when one is on
            // the stage (a still, or an animation's first frame in a preview).
            draw: if on_mpv {
                Some(Draw::Mpv)
            } else if c.still.is_some() && kind.is_some_and(Kind::is_image) {
                Some(Draw::Native)
            } else {
                None
            },
            pixels,
            format: pick.and_then(|p| p.probe.as_ref()?.format).map(|f| f.name()),
            shown,
            exif: meta.and_then(|m| m.exif.clone()),
            stream: on_mpv.then(|| self.stream.clone()),
            audio: meta.and_then(|m| m.audio.clone()),
            font: c.font_facts(),
        }
    }

    /// The decode notifications and the player's events.
    pub fn subscription(&self) -> Subscription<Message> {
        let decoded = Subscription::run_with(("hecate-scry-decoded", self.id), |data| {
            let rx = decoded_receivers().lock().unwrap().remove(&data.1);
            use iced::futures::StreamExt;
            iced::futures::stream::iter(rx).flatten()
        })
        .map(Message::Decoded);
        match &self.player {
            Some(p) => Subscription::batch([decoded, p.events().map(Message::Mpv)]),
            None => decoded,
        }
    }

    /// The stage: the file, filling the space it is given.
    pub fn view(&self) -> Element<'_, Message> {
        responsive(move |size| {
            self.stage.set(size);
            self.stage_view(size)
        })
        .into()
    }

    fn stage_view(&self, size: Size) -> Element<'_, Message> {
        let Some(c) = &self.cur else {
            return self.backdrop(space::horizontal().into());
        };
        let Some(pick) = c.pick.as_deref() else {
            // Picking takes a few ms; a still decoded ahead shows at once.
            return match &c.still {
                Some(s) => self.still_stage(s),
                None => self.backdrop(space::horizontal().into()),
            };
        };
        if pick.kind == Kind::Audio {
            return self.audio_stage(c, size);
        }
        if pick.kind == Kind::Font {
            return self.font_stage(c);
        }
        if c.loaded
            && let Some(p) = &self.player
        {
            return self.video_stage(p);
        }
        let draw = effective(c, pick);
        if let Some(err) = c
            .mpv_failed
            .as_ref()
            .or(self.player_error.as_ref().filter(|_| draw == Draw::Mpv))
        {
            return self.note(&c.path, err, None);
        }
        let shown = c.derived.as_ref().or(c.still.as_ref());
        match draw {
            Draw::Native => match (shown, &c.still_failed) {
                (Some(s), _) => self.still_stage(s),
                (None, Some(err)) => match &self.opts.play_hint {
                    Some(h) => self.note(&c.path, &format!("scry can't draw this: {err}"), Some(h)),
                    None => self.note(&c.path, err, None),
                },
                (None, None) => self.backdrop(space::horizontal().into()),
            },
            Draw::Mpv => {
                // Not playing (yet): a poster, the first frame, or a card saying what it is.
                let picture = if pick.kind == Kind::Video {
                    c.poster.as_ref()
                } else {
                    shown
                };
                let hint = self.opts.play_hint.as_ref();
                match picture {
                    Some(s) => {
                        let stage = self.still_stage(s);
                        match hint {
                            Some(h) => stack![stage, hint_corner(h)].into(),
                            None => stage,
                        }
                    }
                    None if pick.kind == Kind::Video && !c.poster_done => {
                        self.backdrop(space::horizontal().into())
                    }
                    None => self.note(&c.path, kind_line(pick.kind), hint),
                }
            }
        }
    }

    fn backdrop<'a>(&self, content: Element<'a, Message>) -> Element<'a, Message> {
        let bg = background_color(self.view.background);
        container(content)
            .width(Length::Fill)
            .height(Length::Fill)
            .style(move |_| container::Style {
                background: Some(bg.into()),
                ..Default::default()
            })
            .into()
    }

    fn still_stage<'a>(&'a self, s: &'a Shown) -> Element<'a, Message> {
        let w = still::still(s, &self.view);
        if self.opts.mouse {
            w.on_change(Message::StillView).into()
        } else {
            w.into()
        }
    }

    fn video_stage<'a>(&'a self, p: &'a Player) -> Element<'a, Message> {
        let video = hecate_mpv::video(p).waiting(background_color(self.view.background));
        if !self.opts.mouse {
            return video.into();
        }
        mouse_area(video)
            .on_move(Message::Pointer)
            .on_press(Message::Press)
            .on_release(Message::Release)
            .on_scroll(Message::Wheel)
            .on_double_click(Message::DoubleClick)
            .interaction(if self.drag.is_some() {
                mouse::Interaction::Grabbing
            } else {
                mouse::Interaction::Grab
            })
            .into()
    }

    /// The board's audio stage: the cover, and the tags beside it (under it when narrow).
    fn audio_stage<'a>(&'a self, c: &'a Current, size: Size) -> Element<'a, Message> {
        let meta = c.meta.as_ref().and_then(|m| m.audio.as_deref());
        let wide = size.width >= 640.0;
        let side = if wide {
            (size.width * 0.42).min(size.height - 48.0).clamp(96.0, 560.0)
        } else {
            (size.width - 32.0).min(size.height * 0.55).clamp(64.0, 420.0)
        };
        let cover: Element<'a, Message> = match &c.poster {
            Some(s) => container(still::still(s, &self.cover_view))
                .width(side)
                .height(side)
                .into(),
            None => container(haiiro_iced::dith(haiiro_iced::Dith::Low))
                .width(side)
                .height(side)
                .into(),
        };
        let name = c
            .path
            .file_stem()
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_default();
        let title = meta.and_then(|m| m.title.clone()).unwrap_or(name);
        let mut tags = column![display(title, if wide { 40.0 } else { 28.0 }).wrap()].spacing(8);
        if let Some(a) = meta.and_then(|m| m.album.clone()) {
            tags = tags.push(text(Role::Body, a).ink(Ink::Iris));
        }
        let by: Vec<String> = [
            meta.and_then(|m| m.artist.clone()),
            meta.and_then(|m| m.year).map(|y| y.to_string()),
        ]
        .into_iter()
        .flatten()
        .collect();
        if !by.is_empty() {
            tags = tags.push(text(Role::Body, by.join(" · ")).ink(Ink::Subtle));
        }
        let mut rows = Vec::new();
        if let Some(m) = meta
            && let Some(t) = m.track
        {
            rows.push((
                "track",
                match m.track_total {
                    Some(n) => format!("{t} of {n}"),
                    None => t.to_string(),
                },
            ));
        }
        let info = self.info();
        for s in info.sections() {
            for (k, v) in s.rows {
                if matches!(k, "format" | "length" | "gain" | "audio") {
                    rows.push((k, v));
                }
            }
        }
        if let Some(b) = info.bytes {
            rows.push(("size", info::size(b)));
        }
        let mut kv = column![].spacing(6);
        for (k, v) in rows {
            kv = kv.push(row![
                container(text(Role::Body, k).ink(Ink::Muted)).width(120),
                text(Role::Body, v).ink(Ink::Text),
            ]);
        }
        tags = tags.push(space::vertical().height(12)).push(kv);
        if !c.loaded
            && let Some(h) = &self.opts.play_hint
        {
            tags = tags.push(space::vertical().height(12)).push(hint_line(h));
        }
        let body: Element<'a, Message> = if wide {
            row![cover, container(tags).width(Length::Fill)]
                .spacing(40)
                .align_y(iced::Alignment::Center)
                .into()
        } else {
            column![cover, tags].spacing(16).into()
        };
        self.backdrop(
            container(body)
                .padding([24, 28])
                .center_y(Length::Fill)
                .width(Length::Fill)
                .into(),
        )
    }

    /// A card in the middle of the stage: the file's name and a line about it.
    fn note<'a>(&self, path: &Path, line: &str, hint: Option<&'a (String, String)>) -> Element<'a, Message> {
        let name = path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        let mut col = column![
            text(Role::Body, name).ink(Ink::Text),
            text(Role::Caption, line.to_owned()).ink(Ink::Subtle).wrap(),
        ]
        .spacing(6)
        .align_x(iced::Alignment::Center);
        if let Some(h) = hint {
            col = col.push(space::vertical().height(6)).push(hint_line(h));
        }
        self.backdrop(container(col).center(Length::Fill).padding(16).into())
    }
}

const OBSERVED: &[(&str, hecate_mpv::Format)] = {
    use hecate_mpv::Format as F;
    &[
        ("pause", F::Flag),
        ("time-pos", F::Double),
        ("duration", F::Double),
        ("eof-reached", F::Flag),
        ("video-params/dw", F::Int),
        ("video-params/dh", F::Int),
        ("video-format", F::String),
        ("container-fps", F::Double),
        ("hwdec-current", F::String),
        ("audio-codec-name", F::String),
        ("audio-params/samplerate", F::Int),
        ("audio-params/channel-count", F::Int),
    ]
};

fn effective(c: &Current, pick: &Pick) -> Draw {
    c.forced.unwrap_or(pick.draw)
}

fn background_color(b: Background) -> Color {
    match b {
        Background::Black => Color::BLACK,
        Background::Haiiro | Background::Checker => hex(palette::BASE),
    }
}

fn kind_line(kind: Kind) -> &'static str {
    match kind {
        Kind::Video => "a video",
        Kind::Animated => "an animation",
        Kind::Hdr => "an hdr picture",
        Kind::Audio => "audio",
        Kind::Font => "a font",
        Kind::Still => "a picture scry can't draw itself",
        Kind::Other => "nothing scry knows how to show",
    }
}

fn shown_words(fit: bool, scale: f32) -> String {
    let pct = (scale * 100.0).round();
    if fit {
        format!("fit · {pct}%")
    } else if (scale - 1.0).abs() < 1e-3 {
        "1:1".into()
    } else {
        format!("{pct}%")
    }
}

fn hint_line<'a>(h: &(String, String)) -> Element<'a, Message> {
    row![
        keycap(h.0.clone()),
        text(Role::Caption, h.1.clone()).ink(Ink::Subtle)
    ]
    .spacing(6)
    .align_y(iced::Alignment::Center)
    .into()
}

fn hint_corner<'a>(h: &(String, String)) -> Element<'a, Message> {
    container(container(hint_line(h)).padding([4, 8]).style(|_| {
        container::Style {
            background: Some(
                Color {
                    a: 0.85,
                    ..hex(palette::BASE)
                }
                .into(),
            ),
            ..Default::default()
        }
    }))
    .padding(12)
    .width(Length::Fill)
    .height(Length::Fill)
    .align_bottom(Length::Fill)
    .align_left(Length::Fill)
    .into()
}

fn still_placeholder() -> Arc<Shown> {
    Arc::new(Shown::new(Still {
        width: 1,
        height: 1,
        rgba: vec![0, 0, 0, 0],
        format: hecate_preview::decode::Format::Png,
        source_size: (1, 1),
        path: PathBuf::new(),
    }))
}

/// Flips then the dither, as a new still. Runs on a worker.
fn derive_still(still: &Shown, (flip_h, flip_v, dither): (bool, bool, bool)) -> Shown {
    let mut s = still.clone();
    if flip_h {
        s = s.flipped(true);
    }
    if flip_v {
        s = s.flipped(false);
    }
    if dither
        && let iced::advanced::image::Handle::Rgba { pixels, .. } = &s.handle
        && let Some(img) = image::RgbaImage::from_raw(s.width, s.height, pixels.to_vec())
    {
        let cell = dither::cell_for(s.width, s.height);
        let out = dither::dither_haiiro(&img, cell);
        s = Shown::new(Still {
            width: s.width,
            height: s.height,
            rgba: out.into_raw(),
            format: s.format,
            source_size: s.source_size,
            path: s.path.clone(),
        });
    }
    s
}

/// Wrap the window's root for every [`Scry`] in it (see [`hecate_mpv::host`]): needed so a
/// stage that isn't drawn unmaps mpv's subsurface.
pub fn host<'a, M: 'a>(scrys: &[&Scry], content: impl Into<Element<'a, M>>) -> Element<'a, M> {
    let players: Vec<&Player> = scrys.iter().filter_map(|s| s.player()).collect();
    hecate_mpv::host(&players, content)
}

#[cfg(test)]
mod tests;
