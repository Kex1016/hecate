//! Free widgets: type, glyphs and pixel shapes straight on the blobs, with the clearing under
//! them instead of a window.

use std::cell::RefCell;
use std::collections::HashMap;

use iced::advanced::image::{self, Renderer as _};
use iced::widget::{Column, Row};
use iced::{Element, Length, Rectangle};

use crate::access;
use crate::deco::deco;
use crate::draw;
use crate::text::{rich_role, seg};
use crate::tokens::{CLEARING_FILL, FREE_CLEARING_X, FREE_CLEARING_Y, Ink, Role, SHADOW_TITLE};

thread_local! {
    static CLEARINGS: RefCell<HashMap<(u32, u32, bool), image::Handle>> = RefCell::new(HashMap::new());
}

/// The clearing as an image `w` by `h`: clearing-fill inside 64% of the ellipse that touches
/// the box's sides, the 2x2 base checker out to 84%, nothing past it. Under stronger contrast
/// the whole of it is flat clearing-fill.
pub fn clearing_image(w: u32, h: u32) -> image::Handle {
    let strong = access::strong();
    CLEARINGS.with(|c| {
        let mut c = c.borrow_mut();
        if c.len() > 32 && !c.contains_key(&(w, h, strong)) {
            c.clear();
        }
        c.entry((w, h, strong))
            .or_insert_with(|| {
                let fill = CLEARING_FILL.into_rgba8();
                let base = Ink::Base.color().into_rgba8();
                let (rx, ry) = (w as f32 / 2., h as f32 / 2.);
                let mut px = Vec::with_capacity((w * h * 4) as usize);
                for y in 0..h {
                    for x in 0..w {
                        let dx = (x as f32 + 0.5 - rx) / rx;
                        let dy = (y as f32 + 0.5 - ry) / ry;
                        let d = (dx * dx + dy * dy).sqrt();
                        let checker = (x / 2 + y / 2) % 2 == 0;
                        let p = if strong && d < 0.84 {
                            fill
                        } else if d < 0.64 {
                            if checker { base } else { fill }
                        } else if d < 0.84 && checker {
                            base
                        } else {
                            [0, 0, 0, 0]
                        };
                        px.extend_from_slice(&p);
                    }
                }
                image::Handle::from_rgba(w, h, px)
            })
            .clone()
    })
}

/// Paints the clearing around `content` (the widget's box): it reaches 36px past the sides
/// and 28px past the top and bottom.
pub fn paint_clearing(renderer: &mut draw::Renderer, content: Rectangle) {
    let b = Rectangle {
        x: (content.x - FREE_CLEARING_X).round(),
        y: (content.y - FREE_CLEARING_Y).round(),
        width: (content.width + 2. * FREE_CLEARING_X).round(),
        height: (content.height + 2. * FREE_CLEARING_Y).round(),
    };
    let handle = clearing_image(b.width.max(1.) as u32, b.height.max(1.) as u32);
    renderer.draw_image(
        image::Image {
            filter_method: image::FilterMethod::Nearest,
            snap: true,
            ..image::Image::new(handle)
        },
        b,
        b,
    );
}

/// A widget with no window. The first line is its prompt-line label (`» df -h`, the command
/// that would print it), the children stack 6px apart under it, and `art` sits 16px to the
/// left. Text inside should come from [`crate::text::free`] (the 2px base shadow).
///
/// ```ignore
/// FreeWidget::new("uptime")
///     .push(free(Role::Nav, "3h 12m"))
///     .push(free(Role::Code, "up since 18:22").ink(Ink::Subtle))
/// ```
pub struct FreeWidget<'a, M> {
    label: String,
    mark: Option<String>,
    art: Option<Element<'a, M>>,
    children: Vec<Element<'a, M>>,
    clearing: bool,
    width: Length,
}

impl<'a, M: 'a> FreeWidget<'a, M> {
    /// A free widget labelled with the command `label`.
    pub fn new(label: impl Into<String>) -> Self {
        Self {
            label: label.into(),
            mark: None,
            art: None,
            children: Vec::new(),
            clearing: true,
            width: Length::Shrink,
        }
    }

    /// A glyph before the label, in iris (`♪` for the music widgets).
    pub fn mark(mut self, mark: impl Into<String>) -> Self {
        self.mark = Some(mark.into());
        self
    }

    /// A picture to the left of the column.
    pub fn art(mut self, art: impl Into<Element<'a, M>>) -> Self {
        self.art = Some(art.into());
        self
    }

    /// A line or shape under the label.
    pub fn push(mut self, child: impl Into<Element<'a, M>>) -> Self {
        self.children.push(child.into());
        self
    }

    /// Whether the clearing is drawn (off when a shared layer draws them all).
    pub fn clearing(mut self, on: bool) -> Self {
        self.clearing = on;
        self
    }

    /// The width of the widget.
    pub fn width(mut self, width: impl Into<Length>) -> Self {
        self.width = width.into();
        self
    }
}

impl<'a, M: 'a> From<FreeWidget<'a, M>> for Element<'a, M> {
    fn from(f: FreeWidget<'a, M>) -> Self {
        let mut label = Vec::new();
        if let Some(m) = f.mark {
            label.push(seg(format!("{m} "), Ink::Iris));
        }
        label.push(seg("» ", Ink::Rose));
        label.push(seg(f.label, Ink::Subtle));
        let mut col = Column::new().spacing(6);
        if !label.is_empty() {
            col = col.push(rich_role(Role::Caption, label));
        }
        let col = col.extend(f.children);
        let body: Element<'a, M> = match f.art {
            Some(art) => Row::with_children([art, col.into()]).spacing(16).into(),
            None => col.into(),
        };
        let clearing = f.clearing;
        deco(body)
            .width(f.width)
            .fg(Ink::Text)
            .layered()
            .under(move |r, b| {
                if clearing {
                    paint_clearing(r, b)
                }
            })
            .into()
    }
}

/// Album art or a portrait on the 8px hard base shadow (`shadow-art`).
pub fn free_art<'a, M: 'a>(art: impl Into<Element<'a, M>>) -> Element<'a, M> {
    deco(art)
        .padding(iced::Padding {
            right: SHADOW_TITLE,
            bottom: SHADOW_TITLE,
            ..iced::Padding::ZERO
        })
        .under(|r, b| {
            let inner = Rectangle {
                x: b.x + SHADOW_TITLE,
                y: b.y + SHADOW_TITLE,
                width: b.width - SHADOW_TITLE,
                height: b.height - SHADOW_TITLE,
            };
            draw::rect(r, inner, Ink::Base);
        })
        .into()
}
