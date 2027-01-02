//! One `StatusNotifierItem`'s properties, read leniently.

use std::sync::Arc;

use crate::services::value::{Lean, LeanProps, PropsExt, Scaled};

/// The longest text kept, in characters.
pub(super) const TEXT: usize = 1000;
/// Sizes of one icon that are kept, and the longest side of one.
const SIZES: usize = 16;
const SIDE: i32 = 1024;

/// One size of an icon, RGBA8 (converted from the item's ARGB32 in network order).
#[derive(Debug, Clone, PartialEq)]
pub struct Pixmap {
    pub width: u32,
    pub height: u32,
    pub rgba: Arc<Vec<u8>>,
}

/// An icon by name (looked up in the theme, then in `theme_path`) and/or pixmaps.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Icon {
    pub name: String,
    pub pixmaps: Vec<Pixmap>,
}

impl Icon {
    /// The pixmap closest to `size` px (the smallest one at least that big, else the biggest).
    pub fn pixmap(&self, size: u32) -> Option<&Pixmap> {
        self.pixmaps
            .iter()
            .filter(|p| p.width >= size)
            .min_by_key(|p| p.width)
            .or_else(|| self.pixmaps.iter().max_by_key(|p| p.width))
    }

    pub fn is_empty(&self) -> bool {
        self.name.is_empty() && self.pixmaps.is_empty()
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum ItemStatus {
    Passive,
    #[default]
    Active,
    NeedsAttention,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Tooltip {
    pub icon: Icon,
    pub title: String,
    pub description: String,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Item {
    /// `<bus name><object path>`, what commands name.
    pub key: String,
    /// The app's own id (what `tray.pinnedItems` lists).
    pub id: String,
    pub title: String,
    pub category: String,
    pub status: ItemStatus,
    pub icon: Icon,
    pub overlay: Icon,
    pub attention: Icon,
    pub icon_theme_path: String,
    pub tooltip: Tooltip,
    /// Has only a menu: a click opens it instead of `Activate`.
    pub item_is_menu: bool,
    /// The dbusmenu object, if any.
    pub menu: Option<String>,
}

impl Item {
    /// What the bar shows: the attention icon while it needs attention.
    pub fn shown_icon(&self) -> &Icon {
        if self.status == ItemStatus::NeedsAttention && !self.attention.is_empty() {
            &self.attention
        } else {
            &self.icon
        }
    }

    /// The tooltip text (`TrayService.getTooltipForItem`).
    pub fn tooltip_text(&self, show_id: bool) -> String {
        let mut s = if !self.tooltip.title.is_empty() {
            self.tooltip.title.clone()
        } else if !self.title.is_empty() {
            self.title.clone()
        } else {
            self.id.clone()
        };
        if !self.tooltip.description.is_empty() {
            s.push_str(" • ");
            s.push_str(&self.tooltip.description);
        }
        if show_id {
            s.push_str(&format!("\n[{}]", self.id));
        }
        s
    }

    pub fn merge(&mut self, p: &LeanProps) {
        if let Some(v) = p.str("Id") {
            self.id = cut(v);
        }
        if let Some(v) = p.str("Title") {
            self.title = cut(v);
        }
        if let Some(v) = p.str("Category") {
            self.category = v;
        }
        if let Some(v) = p.str("Status") {
            self.status = match v.as_str() {
                "Passive" => ItemStatus::Passive,
                "NeedsAttention" => ItemStatus::NeedsAttention,
                _ => ItemStatus::Active,
            };
        }
        if let Some(v) = p.str("IconName") {
            self.icon.name = v;
        }
        if let Some(Lean::Icons(v)) = p.get("IconPixmap") {
            self.icon.pixmaps = pixmaps(v);
        }
        if let Some(v) = p.str("OverlayIconName") {
            self.overlay.name = v;
        }
        if let Some(Lean::Icons(v)) = p.get("OverlayIconPixmap") {
            self.overlay.pixmaps = pixmaps(v);
        }
        if let Some(v) = p.str("AttentionIconName") {
            self.attention.name = v;
        }
        if let Some(Lean::Icons(v)) = p.get("AttentionIconPixmap") {
            self.attention.pixmaps = pixmaps(v);
        }
        if let Some(v) = p.str("IconThemePath") {
            self.icon_theme_path = v;
        }
        if let Some(Lean::Tooltip(v)) = p.get("ToolTip") {
            self.tooltip = tooltip(v);
        }
        if let Some(v) = p.bool("ItemIsMenu") {
            self.item_is_menu = v;
        }
        if let Some(v) = p.str("Menu") {
            self.menu = (!v.is_empty() && v != "/").then_some(v);
        }
    }
}

/// At most [`TEXT`] characters.
pub(super) fn cut(mut s: String) -> String {
    if let Some((at, _)) = s.char_indices().nth(TEXT) {
        s.truncate(at);
    }
    s
}

/// `a(iiay)`, ARGB32 in network byte order, to RGBA8.
pub fn pixmaps(v: &[Scaled]) -> Vec<Pixmap> {
    v.iter()
        .filter(|(w, h, _)| *w <= SIDE && *h <= SIDE)
        .filter_map(|(w, h, data)| argb_to_rgba(*w, *h, data))
        .take(SIZES)
        .collect()
}

pub fn argb_to_rgba(w: i32, h: i32, data: &[u8]) -> Option<Pixmap> {
    // what the app says and what it sent may differ, and the product may not fit
    let (w, h) = (u32::try_from(w).ok()?, u32::try_from(h).ok()?);
    let pixels = (w as usize).checked_mul(h as usize)?;
    if pixels == 0 || data.len() / 4 < pixels {
        return None;
    }
    let mut rgba = Vec::with_capacity(pixels * 4);
    for [a, r, g, b] in data.as_chunks::<4>().0.iter().take(pixels) {
        rgba.extend_from_slice(&[*r, *g, *b, *a]);
    }
    Some(Pixmap {
        width: w,
        height: h,
        rgba: Arc::new(rgba),
    })
}

/// `(sa(iiay)ss)`: icon name, pixmaps, title, description.
fn tooltip((name, icons, title, description): &(String, Vec<Scaled>, String, String)) -> Tooltip {
    Tooltip {
        icon: Icon {
            name: name.clone(),
            pixmaps: pixmaps(icons),
        },
        title: cut(title.clone()),
        description: cut(description.clone()),
    }
}
