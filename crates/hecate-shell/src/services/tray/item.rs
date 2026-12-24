//! One `StatusNotifierItem`'s properties, read leniently.

use std::sync::Arc;

use zbus::zvariant::Value;

use crate::services::value::{Props, PropsExt};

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

    pub fn merge(&mut self, p: &Props) {
        if let Some(v) = p.str("Id") {
            self.id = v;
        }
        if let Some(v) = p.str("Title") {
            self.title = v;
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
        if let Some(v) = p.get("IconPixmap") {
            self.icon.pixmaps = pixmaps(v);
        }
        if let Some(v) = p.str("OverlayIconName") {
            self.overlay.name = v;
        }
        if let Some(v) = p.get("OverlayIconPixmap") {
            self.overlay.pixmaps = pixmaps(v);
        }
        if let Some(v) = p.str("AttentionIconName") {
            self.attention.name = v;
        }
        if let Some(v) = p.get("AttentionIconPixmap") {
            self.attention.pixmaps = pixmaps(v);
        }
        if let Some(v) = p.str("IconThemePath") {
            self.icon_theme_path = v;
        }
        if let Some(v) = p.get("ToolTip") {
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

fn unwrap<'a>(v: &'a Value<'a>) -> &'a Value<'a> {
    match v {
        Value::Value(b) => unwrap(b),
        v => v,
    }
}

/// `a(iiay)`, ARGB32 in network byte order, to RGBA8.
pub fn pixmaps(v: &Value<'_>) -> Vec<Pixmap> {
    let Value::Array(a) = unwrap(v) else { return vec![] };
    a.iter()
        .filter_map(|e| {
            let Value::Structure(s) = unwrap(e) else {
                return None;
            };
            let f = s.fields();
            let (Some(Value::I32(w)), Some(Value::I32(h))) = (f.first(), f.get(1)) else {
                return None;
            };
            let bytes = bytes(f.get(2)?)?;
            argb_to_rgba(*w, *h, &bytes)
        })
        .collect()
}

fn bytes(v: &Value<'_>) -> Option<Vec<u8>> {
    match unwrap(v) {
        Value::Array(a) => a
            .iter()
            .map(|b| match b {
                Value::U8(b) => Some(*b),
                _ => None,
            })
            .collect(),
        _ => None,
    }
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
fn tooltip(v: &Value<'_>) -> Tooltip {
    let Value::Structure(s) = unwrap(v) else {
        return Tooltip::default();
    };
    let f = s.fields();
    let str_at = |i: usize| f.get(i).and_then(crate::services::value::str).unwrap_or_default();
    Tooltip {
        icon: Icon {
            name: str_at(0),
            pixmaps: f.get(1).map(pixmaps).unwrap_or_default(),
        },
        title: str_at(2),
        description: str_at(3),
    }
}
