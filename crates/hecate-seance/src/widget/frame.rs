//! One picture of the terminal, made on its thread and drawn by the window.

use std::any::Any;
use std::ops::Range;
use std::sync::Arc;

use haiiro_iced::iced::advanced::image::Handle;
use haiiro_iced::iced::{Point, Rectangle, Size as Area};
use haiiro_iced::tokens::palette;

use super::marks::CommandState;
use crate::vt;

/// A colour as `0xrrggbb`, the way [`haiiro_iced::tokens::palette`] writes them.
pub type Rgb = u32;

/// Pixels of a cell before zoom: the VGA face's own grid.
pub(super) const CELL: (u16, u16) = (8, 16);

/// How large the text is: the pixel face has three sizes, 16, 32 and 48.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Zoom {
    #[default]
    One = 1,
    Two = 2,
    Three = 3,
}

impl Zoom {
    pub const fn times(self) -> u16 {
        self as u16
    }

    /// The size of the text in pixels.
    pub const fn text(self) -> u16 {
        CELL.1 * self as u16
    }

    pub const fn larger(self) -> Zoom {
        match self {
            Zoom::One => Zoom::Two,
            _ => Zoom::Three,
        }
    }

    pub const fn smaller(self) -> Zoom {
        match self {
            Zoom::Three => Zoom::Two,
            _ => Zoom::One,
        }
    }
}

/// How many cells there are, and how large they are.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Size {
    pub cols: u16,
    pub rows: u16,
    pub zoom: Zoom,
}

impl Default for Size {
    fn default() -> Self {
        Size {
            cols: 80,
            rows: 24,
            zoom: Zoom::One,
        }
    }
}

impl Size {
    /// The most a window can ask for, so one huge number can't take the memory.
    pub const MOST: (u16, u16) = (1000, 500);

    /// Pixels of a cell.
    pub const fn cell(self) -> (u16, u16) {
        (CELL.0 * self.zoom.times(), CELL.1 * self.zoom.times())
    }

    /// How many cells fit in `area`, with the margins off: at least one.
    pub fn fits(area: Area, zoom: Zoom) -> Size {
        let grid = Grid::at(Point::ORIGIN, zoom);
        let (w, h) = (grid.cell.width, grid.cell.height);
        let count = |room: f32, cell: f32, most: u16| (room / cell).floor().clamp(1., f32::from(most)) as u16;
        Size {
            cols: count(area.width - 2. * grid.origin.x, w, Self::MOST.0),
            rows: count(area.height - 2. * grid.origin.y, h, Self::MOST.1),
            zoom,
        }
    }

    pub(super) fn pack(self) -> u64 {
        u64::from(self.cols) | u64::from(self.rows) << 16 | (self.zoom as u64) << 32
    }
}

/// Where the cells are in the window.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Grid {
    /// The top left corner of the first cell.
    pub origin: Point,
    pub cell: Area,
}

impl Grid {
    /// The grid of a terminal whose widget starts at `corner`: a margin of 12 at the sides and 8 at the
    /// top, times the zoom.
    pub fn at(corner: Point, zoom: Zoom) -> Grid {
        let z = f32::from(zoom.times());
        Grid {
            origin: Point::new(corner.x + 12. * z, corner.y + 8. * z),
            cell: Area::new(f32::from(CELL.0) * z, f32::from(CELL.1) * z),
        }
    }

    /// The cell under a point, held inside `size`.
    pub fn cell_at(&self, point: Point, size: Size) -> (u16, u16) {
        let at = |p: f32, cell: f32, n: u16| (p / cell).floor().clamp(0., f32::from(n.max(1) - 1)) as u16;
        (
            at(point.x - self.origin.x, self.cell.width, size.cols),
            at(point.y - self.origin.y, self.cell.height, size.rows),
        )
    }

    /// Where these cells of a row in view are.
    pub fn cells(&self, row: u16, cols: Range<u16>) -> Rectangle {
        Rectangle::new(
            Point::new(
                self.origin.x + f32::from(cols.start) * self.cell.width,
                self.origin.y + f32::from(row) * self.cell.height,
            ),
            Area::new(f32::from(cols.len() as u16) * self.cell.width, self.cell.height),
        )
    }
}

/// The colours of the grid until a program sets others.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Colors {
    pub background: Rgb,
    pub foreground: Rgb,
    /// `None` is the foreground's.
    pub cursor: Option<Rgb>,
    /// The sixteen a program asks for by number.
    pub palette: [Rgb; 16],
    /// Laid over what is selected, behind the text.
    pub selection: Rgb,
    pub link: Rgb,
}

impl Default for Colors {
    /// haiiro's.
    fn default() -> Self {
        use palette as p;
        Colors {
            background: p::SURFACE,
            foreground: p::TEXT,
            cursor: None,
            palette: [
                p::OVERLAY,
                p::LOVE,
                p::PINE,
                p::GOLD,
                p::FOAM,
                p::IRIS,
                p::ROSE,
                p::TEXT,
                p::MUTED,
                p::LOVE,
                p::PINE,
                p::GOLD,
                p::FOAM,
                p::IRIS,
                p::ROSE,
                p::TEXT,
            ],
            selection: p::IRIS,
            link: p::FOAM,
        }
    }
}

/// `over` on `under` at `part`, mixed as the boards' CSS does. The renderer mixes in linear light, which
/// makes a tint come out much stronger, so nothing see-through is left for it.
pub(super) fn mix(over: Rgb, under: Rgb, part: f32) -> Rgb {
    let one = |shift: u32| {
        let of = |c: Rgb| (c >> shift & 0xff) as f32;
        ((of(over) * part + of(under) * (1. - part)).round() as u32) << shift
    };
    one(16) | one(8) | one(0)
}

pub(super) fn rgb(c: vt::color::Rgb) -> Rgb {
    u32::from(c.r) << 16 | u32::from(c.g) << 8 | u32::from(c.b)
}

pub(super) fn vt_rgb(c: Rgb) -> vt::color::Rgb {
    vt::color::Rgb {
        r: (c >> 16) as u8,
        g: (c >> 8) as u8,
        b: c as u8,
    }
}

/// How one cell looks.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub(super) struct Look {
    /// Which glyph, 0 for none.
    pub glyph: u32,
    pub ink: Rgb,
    pub back: Option<Rgb>,
    pub line: Rgb,
    pub deco: Deco,
}

/// The lines on a cell, and how its glyph is.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub(super) struct Deco {
    pub bits: u8,
    /// A letter of two cells begins here.
    pub wide: bool,
}

impl Deco {
    pub const UNDER: u8 = 1;
    pub const DOUBLE: u8 = 2;
    pub const CURLY: u8 = 4;
    pub const DOTTED: u8 = 8;
    pub const DASHED: u8 = 16;
    pub const STRUCK: u8 = 32;
    pub const OVER: u8 = 64;
    pub const LEANS: u8 = 128;

    pub fn has(self, bit: u8) -> bool {
        self.bits & bit != 0
    }

    /// Whether a line covers this pixel of the cell. The underline is two below the baseline, which is
    /// after the twelfth row.
    pub fn at(self, x: usize, y: usize) -> bool {
        match y {
            0 => self.has(Self::OVER),
            8 => self.has(Self::STRUCK),
            13 => self.has(Self::DOUBLE) || self.has(Self::CURLY) && x % 4 == 1,
            14 => {
                self.has(Self::UNDER)
                    || self.has(Self::CURLY) && x.is_multiple_of(2)
                    || self.has(Self::DOTTED) && x.is_multiple_of(2)
                    || self.has(Self::DASHED) && x % 4 != 3
            }
            15 => self.has(Self::DOUBLE) || self.has(Self::CURLY) && x % 4 == 3,
            _ => false,
        }
    }
}

/// A row, ready to draw. A row that didn't change, or only moved, is the same one as in the last frame.
#[derive(Debug)]
pub struct Line {
    /// Coloured stretches behind the text, from and to a column.
    pub(super) backs: Vec<(u16, u16, Rgb)>,
    /// The colour of the whole row, margins too.
    pub(super) full: Option<Rgb>,
    /// The text, one picture for the row.
    pub(super) ink: Option<Handle>,
    pub(super) looks: Box<[Look]>,
}

/// How the cursor is drawn.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum CursorShape {
    Block,
    Bar,
    Underline,
    Hollow,
}

/// Where typed text goes.
#[derive(Clone, Debug)]
pub struct Cursor {
    /// The cell, in view.
    pub col: u16,
    pub row: u16,
    /// On a letter of two cells.
    pub wide: bool,
    pub shape: CursorShape,
    pub color: Rgb,
    /// The program hid it. The place still counts, for the input method.
    pub hidden: bool,
    /// The letter under a block, in the background's colour.
    pub(super) letter: Option<Handle>,
}

/// Which part of the text is in view, in rows of the whole screen.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Scroll {
    /// Rows kept, the ones on the screen included.
    pub total: u64,
    /// The first row in view.
    pub top: u64,
    pub rows: u16,
}

impl Scroll {
    /// The newest output is in view.
    pub fn at_bottom(self) -> bool {
        self.top + u64::from(self.rows) >= self.total
    }

    /// How many rows are below what is in view.
    pub fn below(self) -> u64 {
        self.total.saturating_sub(self.top + u64::from(self.rows))
    }
}

/// Where a picture is between the text and what is behind it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum PictureLayer {
    BelowBackground,
    BelowText,
    AboveText,
}

/// A picture a program put in the grid.
#[derive(Clone, Debug)]
pub struct Picture {
    pub layer: PictureLayer,
    /// Where it goes, in pixels from the grid's origin at this frame's zoom. It can reach outside.
    pub bounds: Rectangle,
    /// `None` when it is over the limit and not drawn: what it measures is told in its place.
    pub(super) image: Option<Shown>,
    pub size: (u32, u32),
}

#[derive(Clone, Debug)]
pub(super) struct Shown {
    pub handle: Handle,
    /// Where the whole picture would be, for `bounds` to be the part that is asked for.
    pub whole: Rectangle,
}

/// One picture of the terminal.
#[derive(Debug)]
pub struct Frame {
    /// Counts up. The window says which one it has drawn.
    pub seq: u64,
    pub size: Size,
    pub background: Rgb,
    pub foreground: Rgb,
    /// The rows in view, from the top.
    pub lines: Vec<Arc<Line>>,
    pub cursor: Option<Cursor>,
    pub scroll: Scroll,
    /// Where commands began: the row in view, and how the command is doing.
    pub marks: Vec<(u16, CommandState)>,
    /// From the back to the front.
    pub pictures: Vec<Picture>,
    /// The program wants the mouse for itself.
    pub mouse: bool,
    /// It also wants to hear where the pointer goes with no button held.
    pub motion: bool,
    /// The pointer the program asked for.
    pub pointer: vt::mouse::Shape,
    /// A full screen program has the screen: there is no scrollback in it.
    pub alternate: bool,
    /// What is typed isn't shown, as for a password.
    pub secret: bool,
    pub(super) guest: Option<Arc<dyn Any + Send + Sync>>,
}

impl Frame {
    /// What the [`Guest`](super::Guest) attached to this frame.
    pub fn guest<T: 'static>(&self) -> Option<&T> {
        self.guest.as_deref()?.downcast_ref()
    }

    pub(super) fn blank(size: Size, colors: &Colors) -> Frame {
        Frame {
            seq: 0,
            size,
            background: colors.background,
            foreground: colors.foreground,
            lines: Vec::new(),
            cursor: None,
            scroll: Scroll {
                total: u64::from(size.rows),
                top: 0,
                rows: size.rows,
            },
            marks: Vec::new(),
            pictures: Vec::new(),
            mouse: false,
            motion: false,
            pointer: vt::mouse::Shape::Text,
            alternate: false,
            secret: false,
            guest: None,
        }
    }
}
