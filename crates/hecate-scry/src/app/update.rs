//! What each message does: keys through the keymap, the commands, the player's events, MPRIS,
//! the pad and the slideshow.

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use haiiro_iced::iced::{Task, Vector, clipboard, window};
use hecate_keys::{Key, KeyCode, Outcome};
use hecate_mpv::{Event as MpvEvent, Value};
use hecate_scry::{Background, FontBackground, Kind};

use super::bus::Bus;
use super::keys::{self, Arrow, Command, PromptMove, Track};
use super::script::{self, Step};
use super::{App, Event, Help, Message, Prompt, PromptFor, Screen, files, pad};
use crate::gallery::{self, Gallery};
use crate::media::{self, TrackKind, mpris};

/// A pending chord resolves to its shorter match after this long.
const CHORD_WAIT: Duration = Duration::from_millis(900);
/// Pixels a pan key moves the picture.
const PAN_STEP: f32 = 64.;

const BACKGROUNDS: [Background; 3] = [Background::Black, Background::Checker, Background::Haiiro];

pub fn background_index(b: Background) -> usize {
    BACKGROUNDS.iter().position(|x| *x == b).unwrap_or(2)
}

impl App {
    pub fn update(&mut self, msg: Message) -> Task<Message> {
        let task = self.handle(msg);
        let mpris = self.publish_mpris(false);
        Task::batch([task, mpris])
    }

    fn handle(&mut self, msg: Message) -> Task<Message> {
        match msg {
            Message::Opened(Some(id)) => {
                self.window = Some(id);
                self.scry.attach(id).map(Message::Scry)
            }
            // no window to attach to: a load that waited goes on without
            Message::Opened(None) => self.on_scry(hecate_scry::Message::Handles(None)),
            Message::Scry(m) => self.on_scry(m),
            Message::Key {
                key,
                modified,
                mods,
                text,
            } => {
                self.pad_mode = false;
                match keys::from_iced(&key, &modified, mods) {
                    Some(k) => self.on_key(k, text),
                    None => Task::none(),
                }
            }
            Message::Bus(e) => self.on_bus(e),
            Message::Mpris(c) => self.on_mpris(c),
            Message::Pad(input) => self.on_pad(input),
            Message::Route(r) => self.on_route(r),
            Message::Tick => self.tick(),
            Message::Resized(s) => {
                self.size = s;
                self.want_thumbs();
                Task::none()
            }
            Message::CloseRequested => haiiro_iced::iced::exit(),
            Message::Pick(i) => {
                self.gallery.set_cursor(i);
                Task::none()
            }
            Message::GridOpen(i) => {
                self.gallery.set_cursor(i);
                self.screen = Screen::Single;
                self.open_current()
            }
            Message::GridWheel(rows) => {
                let (c, r) = self.grid_layout();
                let by = if rows.abs() < 1. {
                    rows.signum()
                } else {
                    rows.round()
                };
                self.gallery.scroll(by as i64, c, r);
                self.want_thumbs();
                Task::none()
            }
            Message::StripPick(i) => {
                self.gallery.set_cursor(i);
                self.open_current()
            }
            Message::Background(i) => {
                self.background = BACKGROUNDS[i.min(2)];
                self.scry.set_background(self.background);
                Task::none()
            }
            Message::FontBackground(i) => self
                .scry
                .set_font_background(FontBackground::ALL[i.min(2)])
                .map(Message::Scry),
            Message::Size(i) => {
                self.gallery.size = i.min(gallery::SIZES.len() - 1);
                self.want_thumbs();
                Task::none()
            }
            Message::Show(i) => {
                self.gallery.set_show(i);
                self.want_thumbs();
                Task::none()
            }
            Message::SeekTo(f) => {
                if let Some(d) = self.scry.playback().duration {
                    self.scry.seek(f as f64 * d, true);
                    self.seeked = true;
                }
                Task::none()
            }
            Message::SeekHover(f) => {
                self.media.hover = f;
                self.seek_preview()
            }
            Message::SeekDrop(f) => {
                let hidden = self.update(Message::SeekHover(None));
                Task::batch([hidden, self.update(Message::SeekTo(f))])
            }
            Message::Volume(v) => {
                if let Some(p) = self.scry.player() {
                    self.media.set_volume(p, v);
                }
                Task::none()
            }
            Message::Track(kind, id) => {
                if let Some(p) = self.scry.player() {
                    self.media.set_track(p, kind, id);
                }
                Task::none()
            }
            Message::Chapter(i) => {
                if let Some(c) = self.media.chapters.get(i) {
                    self.scry.seek(c.time, true);
                    self.seeked = true;
                }
                Task::none()
            }
            Message::PlaylistPick(i) => {
                self.gallery.set_cursor(i);
                self.open_current()
            }
        }
    }

    /// Show the gallery's current file.
    pub fn open_current(&mut self) -> Task<Message> {
        let Some(it) = self.gallery.current().cloned() else {
            return Task::none();
        };
        self.want_thumbs();
        if self.scry.path() == Some(it.path.as_path()) {
            return Task::none();
        }
        self.media.reset();
        self.decode_ahead();
        self.scry.open(it.path).map(Message::Scry)
    }

    /// Decode the pictures around the current file before they are asked for.
    fn decode_ahead(&self) {
        // A font's folder has no pictures in it.
        if !self.gallery.fonts_only() {
            self.scry.focus(&self.gallery.paths(), self.gallery.cursor());
        }
    }

    fn on_scry(&mut self, m: hecate_scry::Message) -> Task<Message> {
        if let hecate_scry::Message::Mpv(e) = &m {
            let path = self.scry.path().map(Path::to_path_buf);
            self.media.event(e, self.scry.player(), path.as_deref());
            if let MpvEvent::Property(name, Value::Flag(true)) = e
                && name == "eof-reached"
            {
                let t = self.scry.update(m).map(Message::Scry);
                return Task::batch([t, self.at_end()]);
            }
        }
        let t = self.scry.update(m).map(Message::Scry);
        if let Some(p) = self.scry.player().cloned() {
            self.media.observe(&p, self.cfg.volume);
        }
        t
    }

    /// The file ran out: the next track (audio, by repeat and shuffle), or the slideshow's
    /// next file.
    fn at_end(&mut self) -> Task<Message> {
        let Some(cur) = self.scry.path().map(Path::to_path_buf) else {
            return Task::none();
        };
        // A file that ends the moment it starts (no stream mpv can play, no sound device)
        // must not run through the whole folder.
        if self.scry.playback().duration.is_none_or(|d| d <= 0.5) {
            self.say("mpv found nothing to play in this file", true);
            return Task::none();
        }
        if self.is_audio() {
            let list = self.audio_list();
            match self.media.next_audio(&list, &cur, 1, true) {
                Some(next) if next == cur => {
                    self.scry.seek(0., true);
                    if let Some(p) = self.scry.player() {
                        let _ = p.set_paused(false);
                    }
                    self.seeked = true;
                    Task::none()
                }
                Some(next) => self.go_to(&next),
                None => Task::none(),
            }
        } else if self.slideshow.is_some() {
            self.slideshow = Some(Instant::now());
            Task::none()
        } else {
            Task::none()
        }
    }

    fn go_to(&mut self, path: &Path) -> Task<Message> {
        match self.gallery.position_of(path) {
            Some(i) => {
                self.gallery.set_cursor(i);
                self.open_current()
            }
            None => Task::none(),
        }
    }

    fn on_bus(&mut self, e: Event) -> Task<Message> {
        match e {
            Event::Listed { dir, items } => {
                if self.gallery.dir.as_deref() != Some(dir.as_path()) {
                    return Task::none();
                }
                self.listing = false;
                let keep = self
                    .scry
                    .path()
                    .map(Path::to_path_buf)
                    .or_else(|| self.gallery.current().map(|i| i.path.clone()));
                let old = std::mem::take(&mut self.gallery);
                let mut g = Gallery::new(Some(dir.clone()), items);
                g.size = old.size;
                g.show = old.show;
                g.filter = old.filter;
                g.marks = old.marks;
                g.refilter(keep.as_deref());
                self.gallery = g;
                if self.screen == Screen::Single {
                    self.decode_ahead();
                }
                let (c, r) = self.grid_layout();
                self.gallery.scroll_to_cursor(c, r);
                self.want_thumbs();
                self.ask_tags(&dir);
                Task::none()
            }
            Event::ListFailed { dir, error } => {
                self.listing = false;
                self.say(format!("{}: {error}", dir.display()), true);
                Task::none()
            }
            Event::Thumb(p, t) => {
                if let Some(d) = t.as_ref().and_then(|t| t.duration) {
                    self.media.durations.entry(p.clone()).or_insert(d);
                }
                self.thumbs.done(p, t);
                Task::none()
            }
            Event::Tags(p, t) => {
                if let Some(d) = t.duration {
                    self.media.durations.entry(p.clone()).or_insert(d);
                }
                self.media.tags.insert(p, t);
                Task::none()
            }
            Event::SeekPreview(p, b, h) => {
                self.preview_busy = false;
                self.media.previews.insert((p, b), h);
                self.seek_preview()
            }
            Event::Trashed { gone, errors } => {
                let showing = self.scry.path().map(Path::to_path_buf);
                for p in &gone {
                    self.thumbs.forget(p);
                }
                self.gallery.remove(&gone);
                if let Some(e) = errors.first() {
                    self.say(e.clone(), true);
                } else {
                    let n = gone.len();
                    self.say(
                        if n == 1 {
                            "moved it to the trash".to_string()
                        } else {
                            format!("moved {n} to the trash")
                        },
                        false,
                    );
                }
                self.want_thumbs();
                if showing.is_some_and(|s| gone.contains(&s)) {
                    if self.gallery.is_empty() {
                        self.screen = Screen::Grid;
                        return Task::none();
                    }
                    if self.screen == Screen::Single {
                        return self.open_current();
                    }
                }
                Task::none()
            }
            Event::Said { text, error } => {
                self.say(text, error);
                Task::none()
            }
        }
    }

    /// Read the tags of the folder's audio once (the playlist's titles and lengths).
    fn ask_tags(&mut self, dir: &Path) {
        if self.tags_asked.as_deref() == Some(dir) {
            return;
        }
        let audio = self.audio_list();
        if audio.is_empty() {
            return;
        }
        self.tags_asked = Some(dir.to_path_buf());
        let bus = Bus::get();
        media::read_tags(audio, move |p, t| bus.send(Event::Tags(p, t)));
    }

    /// Make the seek-bar thumbnail where the pointer is, one at a time.
    fn seek_preview(&mut self) -> Task<Message> {
        let (Some(f), Some(exe), Some(path)) = (self.media.hover, self.thumbnailer.clone(), self.scry.path())
        else {
            return Task::none();
        };
        if self.preview_busy || self.kind() != Some(Kind::Video) {
            return Task::none();
        }
        let b = media::bucket(f);
        let key = (path.to_path_buf(), b);
        if self.media.previews.contains_key(&key) {
            return Task::none();
        }
        self.preview_busy = true;
        let bus = Bus::get();
        let path = path.to_path_buf();
        let _ = std::thread::Builder::new()
            .name("scry-seek".into())
            .spawn(move || {
                let h = media::seek_preview(&exe, &path, b, media::view::PREVIEW_W);
                bus.send(Event::SeekPreview(path, b, h));
            });
        Task::none()
    }

    fn tick(&mut self) -> Task<Message> {
        let now = Instant::now();
        let mut tasks = Vec::new();
        if self.notice.as_ref().is_some_and(|n| now >= n.until) {
            self.notice = None;
        }
        if self
            .pending_at
            .is_some_and(|t| now.duration_since(t) >= CHORD_WAIT)
        {
            let pressed = std::mem::take(&mut self.pending);
            self.pending_at = None;
            let section = self.section();
            if let Some(c) = self.keymap.resolve_pending(section, &pressed) {
                let run = c.run.clone();
                tasks.push(self.run_actions(section, &run));
            }
        }
        if let Some(t) = self.slideshow
            && now >= t
        {
            let waiting = self.is_media() && self.scry.is_playing() && !self.scry.playback().eof;
            if waiting {
                self.slideshow = Some(now + Duration::from_millis(500));
            } else {
                self.gallery.step_round(1);
                self.slideshow = Some(now + Duration::from_secs(self.cfg.slideshow_secs.max(1)));
                tasks.push(self.open_current());
            }
        }
        if self.pad.ticking() {
            let (cmds, pan) = self.pad.tick(now);
            if let Some((dx, dy)) = pan {
                self.scry.pan(Vector::new(dx, dy));
            }
            for c in cmds {
                tasks.push(self.pad_cmd(&c));
            }
        }
        if let Some(s) = self.script.as_mut() {
            let steps = s.due(now);
            let finished = s.finished();
            for st in steps {
                tasks.push(self.script_step(st));
            }
            if finished {
                self.script = None;
            }
        }
        if self.scry.is_playing() && now.duration_since(self.mpris_at) >= Duration::from_millis(500) {
            tasks.push(self.publish_mpris(true));
        }
        Task::batch(tasks)
    }

    fn script_step(&mut self, st: Step) -> Task<Message> {
        match st {
            Step::Wait(_) => Task::none(),
            Step::Key(keys) => Task::batch(
                keys.into_iter()
                    .map(|k| {
                        let text = match k.code {
                            KeyCode::Char(c) if !k.mods.ctrl && !k.mods.alt => Some(c.to_string()),
                            _ => None,
                        };
                        self.on_key(k, text)
                    })
                    .collect::<Vec<_>>(),
            ),
            Step::Type(t) => {
                if let Some(p) = self.prompt.as_mut() {
                    for c in t.chars() {
                        insert(p, c);
                    }
                }
                self.after_edit()
            }
            Step::Pad(b) => {
                let [a, z] = script::press(b);
                Task::batch([Task::done(Message::Pad(a)), Task::done(Message::Pad(z))])
            }
            Step::Axis(a, v) => Task::done(Message::Pad(haiiro_iced::pad::Input::Axis(a, v))),
            Step::Hover(f) => {
                self.media.hover = f;
                self.seek_preview()
            }
            Step::Mark(name) => {
                println!("MARK {name}");
                Task::none()
            }
            Step::Quit => haiiro_iced::iced::exit(),
        }
    }

    // ---- keys ----

    pub fn on_key(&mut self, k: Key, text: Option<String>) -> Task<Message> {
        if self.help.is_some() {
            return self.help_key(&k);
        }
        let section = self.section();
        self.pending.push(k);
        match self.keymap.step(section, &self.pending) {
            Outcome::Run(c) => {
                let run = c.run.clone();
                self.pending.clear();
                self.pending_at = None;
                self.run_actions(section, &run)
            }
            Outcome::Pending(_) => {
                self.pending_at = Some(Instant::now());
                Task::none()
            }
            Outcome::None => {
                let was = std::mem::take(&mut self.pending);
                self.pending_at = None;
                if was.len() > 1 {
                    // A chord broke off: try the key alone.
                    return self.on_key(k, text);
                }
                if let Some(p) = self.prompt.as_mut()
                    && let Some(t) = text.filter(|t| !t.chars().any(char::is_control))
                    && !k.mods.ctrl
                    && !k.mods.alt
                {
                    for c in t.chars() {
                        insert(p, c);
                    }
                    return self.after_edit();
                }
                Task::none()
            }
        }
    }

    fn help_key(&mut self, k: &Key) -> Task<Message> {
        let Some(h) = self.help.as_mut() else {
            return Task::none();
        };
        let n = h.entries.len();
        match k.code {
            KeyCode::Char('j') | KeyCode::Down => h.top = (h.top + 1).min(n.saturating_sub(1)),
            KeyCode::Char('k') | KeyCode::Up => h.top = h.top.saturating_sub(1),
            KeyCode::PageDown => h.top = (h.top + 10).min(n.saturating_sub(1)),
            KeyCode::PageUp => h.top = h.top.saturating_sub(10),
            _ => self.help = None,
        }
        Task::none()
    }

    fn run_actions(&mut self, section: &str, run: &[hecate_keys::Action]) -> Task<Message> {
        let mut tasks = Vec::new();
        for a in run {
            match Command::parse(section, a) {
                Ok(c) => tasks.push(self.run(c)),
                Err(e) => tracing::debug!("{section}: {a}: {e:?}"),
            }
        }
        Task::batch(tasks)
    }

    /// Do a command.
    pub fn run(&mut self, c: Command) -> Task<Message> {
        use Command as C;
        let player = self.scry.player().cloned();
        match c {
            C::Quit => return haiiro_iced::iced::exit(),
            C::Escape => {
                if self.fullscreen {
                    return self.set_fullscreen(false);
                } else if self.slideshow.is_some() {
                    self.slideshow = None;
                    self.say("slideshow stopped", false);
                } else if self.screen == Screen::Grid && self.gallery.filter.is_some() {
                    self.gallery.set_filter(None);
                    self.want_thumbs();
                } else if self.screen == Screen::Grid && self.scry.path().is_some() {
                    self.screen = Screen::Single;
                    return self.open_current();
                }
            }
            C::Help => {
                let section = self.section().to_string();
                self.help = Some(Help {
                    entries: self.keymap.help(&section),
                    section,
                    top: 0,
                });
            }
            C::Arrow(a) => return self.arrow(a),
            C::Zoom(n) if self.is_font() => return self.scry.font_size(n).map(Message::Scry),
            C::Fit { .. } if self.is_font() => return self.scry.font_size_reset().map(Message::Scry),
            C::Background(b) if self.is_font() => {
                let to = match b {
                    Some(Background::Black) => FontBackground::Black,
                    Some(Background::Haiiro) => FontBackground::Haiiro,
                    // A font has paper where a picture has the checker.
                    Some(Background::Checker) => FontBackground::Paper,
                    None => self.scry.font_background().next(),
                };
                return self.scry.set_font_background(to).map(Message::Scry);
            }
            C::Sample => {
                let before = self.scry.sample().map(str::to_owned);
                let text = before.clone().unwrap_or_default();
                self.prompt = Some(Prompt {
                    cursor: text.chars().count(),
                    text,
                    purpose: PromptFor::Sample { before },
                });
            }
            C::Glyphs => return self.scry.toggle_glyphs().map(Message::Scry),
            C::Zoom(n) => {
                if n > 0 {
                    self.scry.zoom_in()
                } else {
                    self.scry.zoom_out()
                }
            }
            C::Fit { toggle } => {
                if toggle {
                    self.scry.toggle_fit()
                } else {
                    self.scry.fit()
                }
            }
            C::Actual => self.scry.actual_size(),
            C::Pan(x, y) => self.scry.pan(Vector::new(x * PAN_STEP, y * PAN_STEP)),
            C::Rotate(n) => {
                if n > 0 {
                    self.scry.rotate_cw()
                } else {
                    self.scry.rotate_ccw()
                }
            }
            C::Flip { horizontal } => return self.scry.flip(horizontal).map(Message::Scry),
            C::Background(b) => {
                self.background = b.unwrap_or_else(|| self.background.next());
                self.scry.set_background(self.background);
            }
            C::Dither => {
                let on = !self.scry.dither();
                return self.scry.set_dither(on).map(Message::Scry);
            }
            C::Path => return self.scry.toggle_draw().map(Message::Scry),
            C::Play => return self.scry.play().map(Message::Scry),
            C::Pause => {
                if self.scry.is_playing() {
                    self.scry.toggle_pause();
                } else {
                    return self.scry.play().map(Message::Scry);
                }
            }
            C::Info => self.info = !self.info,
            C::Fullscreen => return self.set_fullscreen(!self.fullscreen),
            C::Gallery => {
                return match self.screen {
                    Screen::Single => {
                        self.screen = Screen::Grid;
                        let (c, r) = self.grid_layout();
                        self.gallery.scroll_to_cursor(c, r);
                        self.want_thumbs();
                        Task::none()
                    }
                    Screen::Grid => {
                        self.screen = Screen::Single;
                        self.open_current()
                    }
                };
            }
            C::Slideshow => {
                if self.slideshow.take().is_some() {
                    self.say("slideshow stopped", false);
                } else if self.gallery.len() > 1 {
                    self.slideshow =
                        Some(Instant::now() + Duration::from_secs(self.cfg.slideshow_secs.max(1)));
                    self.say(
                        format!("slideshow, {} s a file · Esc stops it", self.cfg.slideshow_secs),
                        false,
                    );
                    if self.screen == Screen::Grid {
                        self.screen = Screen::Single;
                        return self.open_current();
                    }
                }
            }
            C::Yank => {
                let targets = self.targets();
                if targets.is_empty() {
                    return Task::none();
                }
                let n = targets.len();
                let said = if n == 1 {
                    "yanked the file".to_string()
                } else {
                    format!("yanked {n} files")
                };
                // Said only once the clipboard has them.
                let bus = Bus::get();
                background(move || {
                    files::yank(&targets)?;
                    bus.send(Event::Said {
                        text: said,
                        error: false,
                    });
                    Ok(())
                });
            }
            C::CopyPath => {
                let targets = self.targets();
                if targets.is_empty() {
                    return Task::none();
                }
                let n = targets.len();
                self.say(
                    if n == 1 {
                        "copied the path".to_string()
                    } else {
                        format!("copied {n} paths")
                    },
                    false,
                );
                return clipboard::write(files::paths_text(&targets));
            }
            C::Remove => {
                let targets = self.targets();
                if targets.is_empty() {
                    return Task::none();
                }
                if self.scry.path().is_some_and(|p| targets.iter().any(|t| t == p)) {
                    // mpv keeps the file open; let it go before it moves.
                    self.scry.stop();
                }
                let bus = Bus::get();
                let _ = std::thread::Builder::new()
                    .name("scry-trash".into())
                    .spawn(move || {
                        let mut gone = Vec::new();
                        let mut errors = Vec::new();
                        for t in targets {
                            match files::trash(&t) {
                                Ok(_) => gone.push(t),
                                Err(e) => errors.push(e),
                            }
                        }
                        bus.send(Event::Trashed { gone, errors });
                    });
            }
            C::OpenWith => {
                if let Some(t) = self.targets().into_iter().next() {
                    background(move || files::open_with(&t));
                }
            }
            C::Reveal => {
                if let Some(t) = self.targets().into_iter().next() {
                    background(move || files::reveal(&t));
                }
            }
            C::Seek { seconds, absolute } => {
                self.scry.seek(seconds, absolute);
                self.seeked = true;
            }
            C::Chapter(n) => {
                if let Some(p) = &player {
                    self.media.chapter_step(p, n);
                    self.seeked = true;
                }
            }
            C::Speed(s) => {
                if let Some(p) = &player {
                    self.media.speed(p, s);
                }
            }
            C::AbLoop { b } => {
                if let Some(p) = &player {
                    self.media.ab_loop(p, b, self.scry.playback().position);
                }
            }
            C::Volume(v) => {
                if let Some(p) = &player {
                    self.media.volume(p, v);
                }
            }
            C::Mute => {
                if let Some(p) = &player {
                    self.media.mute(p);
                }
            }
            C::Track(t) => {
                if let Some(p) = &player {
                    self.media.cycle_track(
                        p,
                        match t {
                            Track::Audio => TrackKind::Audio,
                            Track::Sub => TrackKind::Sub,
                        },
                    );
                }
            }
            C::Screenshot => {
                if let (Some(p), Some(path)) = (&player, self.scry.path().map(Path::to_path_buf))
                    && self.kind() == Some(Kind::Video)
                {
                    match self.media.screenshot(p, &self.cfg.screenshots, &path) {
                        Ok(f) => self.say(format!("saved {}", hecate_scry::info::home_relative(&f)), false),
                        Err(e) => self.say(format!("no screenshot: {e}"), true),
                    }
                }
            }
            C::Shuffle => {
                let list = self.audio_list();
                let cur = self.scry.path().map(Path::to_path_buf);
                self.media.toggle_shuffle(&list, cur.as_deref());
                self.say(
                    if self.media.shuffle {
                        "shuffled"
                    } else {
                        "in order"
                    },
                    false,
                );
            }
            C::Repeat => {
                self.media.repeat = self.media.repeat.next();
                self.say(self.media.repeat.words(), false);
            }
            C::Open => {
                self.screen = Screen::Single;
                return self.open_current();
            }
            C::Toggle => self.gallery.toggle_mark(),
            C::ToggleAll { on } => self.gallery.mark_all(on),
            C::Filter => {
                let before = self.gallery.filter.clone();
                let text = before.clone().unwrap_or_default();
                self.prompt = Some(Prompt {
                    cursor: text.chars().count(),
                    text,
                    purpose: PromptFor::Filter { before },
                });
            }
            C::Show(o) => {
                let to = o.unwrap_or((self.gallery.show + 1) % gallery::SHOW.len());
                self.gallery.set_show(to);
                self.want_thumbs();
            }
            C::Size(n) => {
                let s = self.gallery.size as i32 + n;
                self.gallery.size = s.clamp(0, gallery::SIZES.len() as i32 - 1) as usize;
                let (c, r) = self.grid_layout();
                self.gallery.scroll_to_cursor(c, r);
                self.want_thumbs();
            }
            C::Rename => {
                if let Some(it) = self.gallery.current() {
                    let text = it.name();
                    let path = it.path.clone();
                    // The cursor before the extension, as file managers do.
                    let stem = Path::new(&text)
                        .file_stem()
                        .map(|s| s.to_string_lossy().chars().count())
                        .unwrap_or(0);
                    self.prompt = Some(Prompt {
                        cursor: stem,
                        text,
                        purpose: PromptFor::Rename(path),
                    });
                }
            }
            C::Close { submit } => return self.close_prompt(submit),
            C::Backspace { under } => {
                if let Some(p) = self.prompt.as_mut() {
                    let mut chars: Vec<char> = p.text.chars().collect();
                    if under {
                        if p.cursor < chars.len() {
                            chars.remove(p.cursor);
                        }
                    } else if p.cursor > 0 {
                        p.cursor -= 1;
                        chars.remove(p.cursor);
                    }
                    p.text = chars.into_iter().collect();
                }
                return self.after_edit();
            }
            C::Move(m) => {
                if let Some(p) = self.prompt.as_mut() {
                    let n = p.text.chars().count();
                    p.cursor = match m {
                        PromptMove::By(by) => (p.cursor as i64 + by).clamp(0, n as i64) as usize,
                        PromptMove::Start => 0,
                        PromptMove::End => n,
                    };
                }
            }
            C::KillToStart => {
                if let Some(p) = self.prompt.as_mut() {
                    p.text = p.text.chars().skip(p.cursor).collect();
                    p.cursor = 0;
                }
                return self.after_edit();
            }
        }
        Task::none()
    }

    /// What `y`, `d`, `o` and `e` act on: the marked files in the grid, else the one under the
    /// cursor (or on show).
    pub fn targets(&self) -> Vec<PathBuf> {
        match self.screen {
            Screen::Grid => self.gallery.targets(),
            Screen::Single => self
                .scry
                .path()
                .map(|p| vec![p.to_path_buf()])
                .unwrap_or_default(),
        }
    }

    fn arrow(&mut self, a: Arrow) -> Task<Message> {
        let (cols, rows) = self.grid_layout();
        if self.screen == Screen::Grid {
            let len = self.gallery.len();
            match a {
                Arrow::By(n) => {
                    self.gallery.step(n);
                }
                Arrow::Up => {
                    self.gallery.step(-(cols as i64));
                }
                Arrow::Down => {
                    self.gallery.step(cols as i64);
                }
                Arrow::PageUp => {
                    self.gallery.step(-((cols * rows) as i64));
                }
                Arrow::PageDown => {
                    self.gallery.step((cols * rows) as i64);
                }
                Arrow::Top => self.gallery.set_cursor(0),
                Arrow::Bottom => self.gallery.set_cursor(len.saturating_sub(1)),
            }
            self.gallery.scroll_to_cursor(cols, rows);
            self.want_thumbs();
            return Task::none();
        }
        // Up and down turn the pages while every glyph of a font shows.
        if self.is_font() && self.scry.all_glyphs() {
            match a {
                Arrow::Up | Arrow::PageUp => return self.scry.glyph_page(-1).map(Message::Scry),
                Arrow::Down | Arrow::PageDown => return self.scry.glyph_page(1).map(Message::Scry),
                _ => {}
            }
        }
        let by = match a {
            Arrow::By(n) => n,
            Arrow::Up | Arrow::PageUp => -1,
            Arrow::Down | Arrow::PageDown => 1,
            Arrow::Top => {
                self.gallery.set_cursor(0);
                return self.open_current();
            }
            Arrow::Bottom => {
                self.gallery.set_cursor(self.gallery.len().saturating_sub(1));
                return self.open_current();
            }
        };
        // Audio in shuffle follows the shuffled order.
        if self.is_audio()
            && self.media.shuffle
            && let Some(cur) = self.scry.path().map(Path::to_path_buf)
        {
            let list = self.audio_list();
            if let Some(next) = self.media.next_audio(&list, &cur, by, false) {
                return self.go_to(&next);
            }
        }
        if !self.gallery.step(by) && self.gallery.len() > 1 {
            self.say(
                if by > 0 {
                    "that was the last one"
                } else {
                    "that was the first one"
                },
                false,
            );
        }
        self.open_current()
    }

    fn set_fullscreen(&mut self, on: bool) -> Task<Message> {
        self.fullscreen = on;
        match self.window {
            Some(id) => window::set_mode(
                id,
                if on {
                    window::Mode::Fullscreen
                } else {
                    window::Mode::Windowed
                },
            ),
            None => Task::none(),
        }
    }

    /// The prompt's text changed: a filter or a sample line applies at once.
    fn after_edit(&mut self) -> Task<Message> {
        match &self.prompt {
            Some(Prompt {
                purpose: PromptFor::Filter { .. },
                text,
                ..
            }) => {
                let f = (!text.is_empty()).then(|| text.clone());
                self.gallery.set_filter(f);
                let (c, r) = self.grid_layout();
                self.gallery.scroll_to_cursor(c, r);
                self.want_thumbs();
                Task::none()
            }
            Some(Prompt {
                purpose: PromptFor::Sample { .. },
                text,
                ..
            }) => self.scry.set_sample(Some(text.clone())).map(Message::Scry),
            _ => Task::none(),
        }
    }

    fn close_prompt(&mut self, submit: bool) -> Task<Message> {
        let Some(p) = self.prompt.take() else {
            return Task::none();
        };
        match p.purpose {
            PromptFor::Sample { before } => {
                if !submit {
                    return self.scry.set_sample(before).map(Message::Scry);
                }
            }
            PromptFor::Filter { before } => {
                if !submit {
                    self.gallery.set_filter(before);
                    self.want_thumbs();
                }
            }
            PromptFor::Rename(from) => {
                if !submit || from.file_name().is_some_and(|n| n.to_string_lossy() == p.text) {
                    return Task::none();
                }
                match files::rename(&from, &p.text) {
                    Ok(to) => {
                        self.thumbs.forget(&from);
                        self.gallery.renamed(&from, &to);
                        self.want_thumbs();
                        self.say(format!("renamed to {}", p.text), false);
                        if self.scry.path() == Some(from.as_path()) {
                            return self.scry.open(to).map(Message::Scry);
                        }
                    }
                    Err(e) => self.say(e, true),
                }
            }
        }
        Task::none()
    }

    // ---- pad ----

    fn on_pad(&mut self, input: haiiro_iced::pad::Input) -> Task<Message> {
        if !self.cfg.pad {
            return Task::none();
        }
        self.pad_mode = true;
        let cmds = self.pad.input(input, Instant::now());
        Task::batch(cmds.iter().map(|c| self.pad_cmd(c)).collect::<Vec<_>>())
    }

    fn on_route(&mut self, r: haiiro_iced::pad::route::Routed) -> Task<Message> {
        use haiiro_iced::pad::{Cmd, route::Routed};
        let now = Instant::now();
        match r {
            Routed::On(kind) if self.cfg.pad => {
                self.pad_mode = true;
                self.pad.pad.set_kind(kind);
                self.pad.last = Some(now);
            }
            Routed::On(_) => {}
            Routed::Off => {
                self.pad_mode = false;
                self.pad.right = (0., 0.);
                self.pad.panned_at = None;
            }
            // the right stick pans (its position comes as `Stick`), it doesn't scroll
            Routed::Cmd(Cmd::Scroll(_)) => {}
            Routed::Cmd(c) if self.pad_mode => {
                self.pad.last = Some(now);
                return self.pad_cmd(&c);
            }
            Routed::Stick(x, y) if self.pad_mode => {
                self.pad.last = Some(now);
                self.pad.right = (x, y);
                self.pad.panned_at.get_or_insert(now);
            }
            Routed::Cmd(_) | Routed::Stick(..) | Routed::View | Routed::LetGo => {}
        }
        Task::none()
    }

    fn pad_cmd(&mut self, c: &haiiro_iced::pad::Cmd) -> Task<Message> {
        let ctx = self.pad_context();
        let ours = pad::command(ctx, c);
        Task::batch(ours.into_iter().map(|c| self.run(c)).collect::<Vec<_>>())
    }

    // ---- MPRIS ----

    fn on_mpris(&mut self, c: mpris::Cmd) -> Task<Message> {
        use mpris::Cmd;
        let player = self.scry.player().cloned();
        match c {
            Cmd::PlayPause => return self.run(Command::Pause),
            Cmd::Play => {
                if let Some(p) = &player {
                    let _ = p.set_paused(false);
                }
            }
            Cmd::Pause => {
                if let Some(p) = &player {
                    let _ = p.set_paused(true);
                }
            }
            Cmd::Stop => self.scry.stop(),
            Cmd::Next => return self.run(Command::Arrow(Arrow::By(1))),
            Cmd::Previous => return self.run(Command::Arrow(Arrow::By(-1))),
            Cmd::Seek(us) => {
                self.scry.seek(us as f64 / 1e6, false);
                self.seeked = true;
            }
            Cmd::SetPosition(us) => {
                self.scry.seek(us as f64 / 1e6, true);
                self.seeked = true;
            }
            Cmd::Volume(v) => {
                if let Some(p) = &player {
                    self.media.set_volume(p, (v * 100.).clamp(0., 150.));
                }
            }
            Cmd::Rate(r) => {
                if let Some(p) = &player {
                    let _ = p.mpv().set_property("speed", r.clamp(0.25, 4.));
                }
            }
            Cmd::Loop(l) => {
                self.media.repeat = match l.as_str() {
                    "Track" => media::Repeat::One,
                    "Playlist" => media::Repeat::Folder,
                    _ => media::Repeat::Off,
                };
            }
            Cmd::Shuffle(on) => {
                if on != self.media.shuffle {
                    return self.run(Command::Shuffle);
                }
            }
            Cmd::Quit => return haiiro_iced::iced::exit(),
        }
        Task::none()
    }

    /// What MPRIS should say now.
    fn snapshot(&mut self) -> mpris::Snapshot {
        use std::hash::{DefaultHasher, Hash, Hasher};
        let kind = self.kind();
        let path = self.scry.path().map(Path::to_path_buf);
        let active = self.scry.is_playing() && matches!(kind, Some(Kind::Video | Kind::Audio));
        let Some(path) = path.filter(|_| active) else {
            return mpris::Snapshot::default();
        };
        let info = self.scry.info();
        let pb = self.scry.playback().clone();
        let audio = info.audio.clone();
        if self.art.as_ref().is_none_or(|(p, _)| *p != path) {
            let url = media::art_file(&path, audio.as_ref().and_then(|a| a.cover.as_deref()))
                .map(|f| format!("file://{}", f.display()));
            self.art = Some((path.clone(), url));
        }
        let mut h = DefaultHasher::new();
        path.hash(&mut h);
        let tag_title = audio.as_ref().and_then(|a| a.title.clone());
        let n = self.gallery.len();
        mpris::Snapshot {
            active: true,
            status: if pb.paused { "Paused" } else { "Playing" },
            title: tag_title
                .or_else(|| self.media.title.clone())
                .or_else(|| Some(info.name())),
            artists: audio
                .as_ref()
                .and_then(|a| a.artist.clone())
                .into_iter()
                .collect(),
            album: audio.as_ref().and_then(|a| a.album.clone()),
            length_us: pb.duration.map(|d| (d * 1e6) as i64),
            art_url: self.art.as_ref().and_then(|(_, u)| u.clone()),
            url: Some(format!("file://{}", path.display())),
            track: h.finish(),
            position_us: (pb.position.unwrap_or(0.) * 1e6) as i64,
            rate: self.media.speed,
            volume: self.media.volume / 100.,
            loop_status: match self.media.repeat {
                media::Repeat::Off => "None",
                media::Repeat::Folder => "Playlist",
                media::Repeat::One => "Track",
            },
            shuffle: self.media.shuffle,
            can_next: n > 1,
            can_previous: n > 1,
            can_seek: pb.duration.is_some(),
        }
    }

    /// Tell MPRIS when something it shows changed (the position at most twice a second, or
    /// when `force`d by the tick).
    fn publish_mpris(&mut self, force: bool) -> Task<Message> {
        let snap = self.snapshot();
        let same = self.mpris_last.as_ref().is_some_and(|l| {
            let mut a = l.clone();
            a.position_us = snap.position_us;
            a == snap
        });
        if same && !force && !self.seeked {
            return Task::none();
        }
        if self.mpris_last.is_none() && !snap.active {
            return Task::none();
        }
        mpris::publish(snap.clone(), std::mem::take(&mut self.seeked));
        self.mpris_last = Some(snap);
        self.mpris_at = Instant::now();
        Task::none()
    }
}

fn insert(p: &mut Prompt, c: char) {
    let mut chars: Vec<char> = p.text.chars().collect();
    let at = p.cursor.min(chars.len());
    chars.insert(at, c);
    p.text = chars.into_iter().collect();
    p.cursor = at + 1;
}

/// Run a blocking file action on a thread; its error comes back as a notice.
fn background(f: impl FnOnce() -> Result<(), String> + Send + 'static) {
    let bus = Bus::get();
    let _ = std::thread::Builder::new()
        .name("scry-portal".into())
        .spawn(move || {
            if let Err(e) = f() {
                bus.send(Event::Said { text: e, error: true });
            }
        });
}
