//! The font on the stage (the ScryFont board): lines at rising sizes and a grid of letters, or
//! every glyph a page at a time. The pictures are drawn off the UI thread by the file alone
//! ([`super::font::Pen`]); a change of size, words, page or paper draws them again.

use std::path::Path;
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, OnceLock};

use cosmic_text::fontdb;
use haiiro_iced::iced::widget::image::Handle;
use haiiro_iced::iced::widget::scrollable::{Direction, Scrollbar};
use haiiro_iced::iced::widget::{Column, Row, container, image, mouse_area, scrollable, space};
use haiiro_iced::iced::{Alignment, Border, Color, Element, Length, Task, mouse};
use haiiro_iced::tokens::{hex, palette};
use haiiro_iced::{Ink, Role, scroll, text};

use super::font::{self, Face, Installed};
use super::font_helper::{self, Ask};
use super::info::FontFacts;
use super::{Current, Message, Mode, Scry, blocking};

/// Glyphs on one page of "every glyph".
pub const PAGE: usize = 208;
/// Pictures are drawn at twice their size on screen, for scaled outputs.
const SHARP: f32 = 2.0;
/// The size of a letter in the grid, and its cell.
const GLYPH: f32 = 22.0;
const CELL: (f32, f32) = (38.0, 37.0);
/// haiiro has no light palette: its night sky is the ink on warm paper.
const PAPER: u32 = 0xfaf4ed;

/// What is behind a font.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum FontBackground {
    Black,
    #[default]
    Haiiro,
    Paper,
}

impl FontBackground {
    pub const ALL: [FontBackground; 3] = [Self::Black, Self::Haiiro, Self::Paper];

    pub fn next(self) -> Self {
        match self {
            Self::Black => Self::Haiiro,
            Self::Haiiro => Self::Paper,
            Self::Paper => Self::Black,
        }
    }

    fn color(self) -> Color {
        match self {
            Self::Black => Color::BLACK,
            Self::Haiiro => hex(palette::BASE),
            Self::Paper => hex(PAPER),
        }
    }

    fn ink(self) -> u32 {
        match self {
            Self::Paper => palette::BASE,
            _ => palette::TEXT,
        }
    }
}

/// How fonts are shown; kept from one file to the next so two can be compared.
pub(super) struct FontSettings {
    scale: f32,
    own: Option<String>,
    all: bool,
    pub(super) page: usize,
    paper: FontBackground,
    /// Of the newest drawing job: older pictures are dropped.
    pub(super) serial: u64,
    /// The helper at work for the file on show.
    pub(super) reading: Option<Stopper>,
}

/// Dropped when the file is left or something newer is asked for: the helper is killed.
pub(super) struct Stopper(Arc<AtomicBool>);

impl Drop for Stopper {
    fn drop(&mut self) {
        self.0.store(true, std::sync::atomic::Ordering::Relaxed);
    }
}

impl FontSettings {
    pub(super) fn new(mode: Mode) -> Self {
        FontSettings {
            // A preview pane is narrow: half size shows whole lines.
            scale: if mode == Mode::Preview { 0.5 } else { 1.0 },
            own: None,
            all: false,
            page: 0,
            paper: FontBackground::default(),
            serial: 0,
            reading: None,
        }
    }
}

/// A font file read into memory.
#[derive(Debug, Clone)]
pub struct LoadedFont {
    data: Arc<Vec<u8>>,
    pub face: Face,
    pub installed: Installed,
}

/// The installed fonts, scanned once. Blocks the first time.
fn system_fonts() -> &'static fontdb::Database {
    static DB: OnceLock<fontdb::Database> = OnceLock::new();
    DB.get_or_init(|| {
        let mut db = fontdb::Database::new();
        db.load_system_fonts();
        db
    })
}

/// Read a font file and what it says. Blocks.
pub fn load(path: &Path) -> Result<LoadedFont, String> {
    load_until(path, &AtomicBool::new(false))
}

fn load_until(path: &Path, stop: &AtomicBool) -> Result<LoadedFont, String> {
    let data = Arc::new(font::file(path)?);
    let face = font_helper::face(data.clone(), stop)?;
    let installed = font::installed(path, &face.family, system_fonts());
    Ok(LoadedFont {
        data,
        face,
        installed,
    })
}

pub(super) fn load_task(generation: u64, path: &Path, fonts: &mut FontSettings) -> Task<Message> {
    let path = path.to_path_buf();
    let stop = Arc::new(AtomicBool::new(false));
    fonts.reading = Some(Stopper(stop.clone()));
    Task::perform(blocking(move || load_until(&path, &stop)), move |f| {
        Message::Font(
            generation,
            Arc::new(f.unwrap_or_else(|| Err("not a font scry can read".into()))),
        )
    })
}

/// One drawing of a font: what to draw, worked out on the UI thread, drawn on a worker.
pub struct FontJob {
    data: Arc<Vec<u8>>,
    /// The sample rows as (size, words); none while every glyph shows.
    pub rows: Vec<(u16, String)>,
    /// The letters of the grid.
    pub cells: Vec<char>,
    pub scale: f32,
    pub ink: u32,
    stop: Arc<AtomicBool>,
}

#[derive(Debug, Clone)]
pub struct Picture {
    handle: Handle,
    /// Size on screen.
    pub width: f32,
    pub height: f32,
}

#[derive(Debug, Clone, Default)]
pub struct FontShot {
    pub rows: Vec<(u16, Option<Picture>)>,
    pub cells: Vec<Option<Picture>>,
    /// Why there are no pictures.
    pub error: Option<String>,
}

impl FontJob {
    /// Draw it. Blocks.
    pub fn run(&self) -> FontShot {
        let ask = Ask::Draw {
            rows: self
                .rows
                .iter()
                .map(|(size, words)| (f32::from(*size) * self.scale * SHARP, words.clone()))
                .collect(),
            cells: self.cells.clone(),
            cell: GLYPH * SHARP,
            ink: self.ink,
        };
        let drawn = match font_helper::pictures(&ask, self.data.clone(), &self.stop) {
            Ok(drawn) => drawn,
            Err(why) => {
                return FontShot {
                    error: Some(why),
                    ..FontShot::default()
                };
            }
        };
        let mut drawn = drawn.into_iter().map(|b| {
            b.map(|b| Picture {
                width: b.width as f32 / SHARP,
                height: b.height as f32 / SHARP,
                handle: Handle::from_rgba(b.width, b.height, b.rgba),
            })
        });
        FontShot {
            rows: self
                .rows
                .iter()
                .map(|(size, _)| (*size, drawn.next().flatten()))
                .collect(),
            cells: drawn.collect(),
            error: None,
        }
    }
}

impl Current {
    fn loaded_font(&self) -> Option<&LoadedFont> {
        self.font.as_deref()?.as_ref().ok()
    }

    pub(super) fn font_facts(&self) -> Option<Arc<FontFacts>> {
        let f = self.loaded_font()?;
        Some(Arc::new(FontFacts {
            face: f.face.clone(),
            installed: f.installed,
        }))
    }
}

impl Scry {
    fn loaded_font(&self) -> Option<&LoadedFont> {
        self.cur.as_ref()?.loaded_font()
    }

    /// What the font on show says about itself.
    pub fn font_face(&self) -> Option<&Face> {
        self.loaded_font().map(|f| &f.face)
    }

    /// Why the font on show can't be drawn.
    pub fn font_error(&self) -> Option<&str> {
        self.cur
            .as_ref()?
            .font
            .as_deref()?
            .as_ref()
            .err()
            .map(String::as_str)
    }

    pub fn font_background(&self) -> FontBackground {
        self.fonts.paper
    }

    /// The person's own sample line, if they typed one.
    pub fn sample(&self) -> Option<&str> {
        self.fonts.own.as_deref()
    }

    /// Whether every glyph shows instead of the sample rows.
    pub fn all_glyphs(&self) -> bool {
        self.fonts.all
    }

    /// Which glyphs are on the page, as (first, last) counted from 1.
    pub fn glyph_range(&self) -> Option<(usize, usize)> {
        let count = self.font_face()?.chars.len();
        let first = self.fonts.page * PAGE;
        Some(((first + 1).min(count), (first + PAGE).min(count)))
    }

    /// The next drawing of the font on show, with its number.
    pub fn font_job(&self) -> Option<(u64, FontJob)> {
        let f = self.loaded_font()?;
        let s = &self.fonts;
        let (rows, cells) = if s.all {
            let cells = f
                .face
                .chars
                .iter()
                .skip(s.page * PAGE)
                .take(PAGE)
                .copied()
                .collect();
            (Vec::new(), cells)
        } else {
            (
                font::sample_lines(&f.face, s.own.as_deref()).to_vec(),
                font::grid_chars(&f.face),
            )
        };
        Some((
            s.serial,
            FontJob {
                data: f.data.clone(),
                rows,
                cells,
                scale: s.scale,
                ink: s.paper.ink(),
                stop: Arc::new(AtomicBool::new(false)),
            },
        ))
    }

    /// Draw the font again, on a worker.
    pub(super) fn draw_font(&mut self) -> Task<Message> {
        self.fonts.serial += 1;
        let Some(generation) = self.cur.as_ref().map(|c| c.generation) else {
            return Task::none();
        };
        let Some((serial, job)) = self.font_job() else {
            return Task::none();
        };
        self.fonts.reading = Some(Stopper(job.stop.clone()));
        Task::perform(blocking(move || job.run()), move |shot| {
            Message::Drawn(generation, serial, Arc::new(shot.unwrap_or_default()))
        })
    }

    /// The sample rows bigger (`by` > 0) or smaller.
    pub fn font_size(&mut self, by: i32) -> Task<Message> {
        // In steps from the start, so that there and back is the same size.
        let base = if self.opts.mode == Mode::Preview { 0.5 } else { 1.0 };
        let step = (self.fonts.scale / base).ln() / 1.25f32.ln();
        let step = (step.round() as i32 + by.signum()).clamp(-4, 4);
        self.fonts.scale = base * 1.25f32.powi(step);
        self.draw_font()
    }

    /// Back to the board's sizes.
    pub fn font_size_reset(&mut self) -> Task<Message> {
        self.fonts.scale = FontSettings::new(self.opts.mode).scale;
        self.draw_font()
    }

    pub fn set_sample(&mut self, own: Option<String>) -> Task<Message> {
        self.fonts.own = own.filter(|o| !o.is_empty());
        self.draw_font()
    }

    pub fn toggle_glyphs(&mut self) -> Task<Message> {
        self.fonts.all = !self.fonts.all;
        self.fonts.page = 0;
        // The old pictures are of the other view.
        if let Some(c) = self.cur.as_mut() {
            c.shot = None;
        }
        self.draw_font()
    }

    /// The next (`by` > 0) or previous page of every glyph.
    pub fn glyph_page(&mut self, by: i32) -> Task<Message> {
        let Some(count) = self.font_face().map(|f| f.chars.len()) else {
            return Task::none();
        };
        if !self.fonts.all {
            return Task::none();
        }
        let last = count.saturating_sub(1) / PAGE;
        let page = (self.fonts.page as i64 + i64::from(by)).clamp(0, last as i64) as usize;
        if page == self.fonts.page {
            return Task::none();
        }
        self.fonts.page = page;
        self.draw_font()
    }

    pub fn set_font_background(&mut self, b: FontBackground) -> Task<Message> {
        self.fonts.paper = b;
        self.draw_font()
    }

    pub(super) fn font_stage<'a>(&'a self, c: &'a Current) -> Element<'a, Message> {
        if let Some(err) = self.font_error() {
            return self.note(&c.path, err, None);
        }
        let paper = self.fonts.paper;
        let shot = c.shot.as_deref();
        if let Some(err) = shot.and_then(|s| s.error.as_deref()) {
            return self.note(&c.path, err, None);
        }
        let mut col = Column::new().spacing(14).padding([16, 20]);
        if let Some(shot) = shot {
            if !shot.rows.is_empty() {
                let mut rows = Column::new().spacing(4);
                for (size, picture) in &shot.rows {
                    let line: Element<'a, Message> = match picture {
                        // A line wider than the stage is cut off, never shrunk: its size
                        // is what the number beside it says.
                        Some(p) => scrollable(container(shown(p)))
                            .direction(Direction::Horizontal(Scrollbar::hidden()))
                            .width(Length::Fill)
                            .into(),
                        None => space::horizontal().into(),
                    };
                    rows = rows.push(
                        Row::new()
                            .push(container(text(Role::Caption, size.to_string()).ink(Ink::Muted)).width(32))
                            .push(line)
                            .align_y(Alignment::Center),
                    );
                }
                col = col.push(rows);
            }
            let cells = shot.cells.iter().map(|picture| {
                let letter: Element<'a, Message> = match picture {
                    Some(p) => shown(p),
                    None => space::horizontal().into(),
                };
                container(letter)
                    .center_x(CELL.0)
                    .center_y(CELL.1)
                    .clip(true)
                    .style(|_| container::Style {
                        border: Border {
                            color: Ink::InkHairline.color(),
                            width: 1.0,
                            radius: 0.into(),
                        },
                        ..container::Style::default()
                    })
                    .into()
            });
            col = col.push(Row::with_children(cells).wrap());
            if self.fonts.all
                && let Some((first, last)) = self.glyph_range()
                && let Some(face) = self.font_face()
            {
                let words = format!("glyphs {first} to {last} of {}", face.chars.len());
                col = col.push(text(Role::Caption, words).ink(Ink::Subtle));
            }
        }
        let page = container(scroll(col).height(Length::Fill).width(Length::Fill))
            .width(Length::Fill)
            .height(Length::Fill)
            .style(move |_| container::Style {
                background: Some(paper.color().into()),
                ..container::Style::default()
            });
        if self.fonts.all && self.opts.mouse {
            mouse_area(page)
                .on_scroll(|d| {
                    let y = match d {
                        mouse::ScrollDelta::Lines { y, .. } | mouse::ScrollDelta::Pixels { y, .. } => y,
                    };
                    Message::GlyphWheel(if y < 0.0 { 1 } else { -1 })
                })
                .into()
        } else {
            page.into()
        }
    }
}

fn shown<'a>(p: &Picture) -> Element<'a, Message> {
    image(p.handle.clone()).width(p.width).height(p.height).into()
}
