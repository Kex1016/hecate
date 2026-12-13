//! Orrery's model: the screens as they are and as they are being edited, laid out in hecate's
//! logical coordinates. No drawing and no I/O here, so all of it is tested on its own.
//!
//! A screen is **in the layout** when it is enabled and mirrors nothing: it has a place and a
//! logical size (its mode over its scale, turned by its rotation). Screens that are off or that
//! mirror another stand on a **shelf** to the right of the layout, where they can be dragged
//! from. Layout screens always touch another one and never overlap: a drop or a keyboard move
//! that leaves a gap or an overlap is settled onto the nearest edge.

use serde::{Deserialize, Serialize};

/// A logical rectangle.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Rect {
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
}

impl Rect {
    pub fn new(x: f64, y: f64, w: f64, h: f64) -> Rect {
        Rect { x, y, w, h }
    }
    pub fn right(&self) -> f64 {
        self.x + self.w
    }
    pub fn bottom(&self) -> f64 {
        self.y + self.h
    }
    pub fn center(&self) -> (f64, f64) {
        (self.x + self.w / 2.0, self.y + self.h / 2.0)
    }
    pub fn contains(&self, x: f64, y: f64) -> bool {
        x >= self.x && x < self.right() && y >= self.y && y < self.bottom()
    }
    /// The area two rectangles share (0 when they only touch).
    pub fn overlap(&self, o: &Rect) -> f64 {
        let w = self.right().min(o.right()) - self.x.max(o.x);
        let h = self.bottom().min(o.bottom()) - self.y.max(o.y);
        if w > EPS && h > EPS { w * h } else { 0.0 }
    }
    /// They share an edge (more than a corner).
    pub fn touches(&self, o: &Rect) -> bool {
        let side_x = (self.right() - o.x).abs() < EPS || (o.right() - self.x).abs() < EPS;
        let side_y = (self.bottom() - o.y).abs() < EPS || (o.bottom() - self.y).abs() < EPS;
        let span_y = self.bottom().min(o.bottom()) - self.y.max(o.y) > EPS;
        let span_x = self.right().min(o.right()) - self.x.max(o.x) > EPS;
        (side_x && span_y) || (side_y && span_x)
    }
    pub fn union(&self, o: &Rect) -> Rect {
        let x = self.x.min(o.x);
        let y = self.y.min(o.y);
        Rect::new(
            x,
            y,
            self.right().max(o.right()) - x,
            self.bottom().max(o.bottom()) - y,
        )
    }
}

const EPS: f64 = 0.5;

/// A rotation (`wl_output.transform`). Flipped ones are kept as they are.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Transform(pub i32);

impl Transform {
    pub const NORMAL: Transform = Transform(0);
    /// 0, 90, 180, 270 (the flip is left as it is).
    pub fn degrees(self) -> i32 {
        (self.0 & 3) * 90
    }
    pub fn flipped(self) -> bool {
        self.0 & 4 != 0
    }
    pub fn with_degrees(self, deg: i32) -> Transform {
        Transform((self.0 & 4) | ((deg / 90) & 3))
    }
    /// Turned sideways: width and height swap.
    pub fn sideways(self) -> bool {
        self.0 & 1 == 1
    }
    /// hecate's config name for it.
    pub fn config_name(self) -> &'static str {
        match self.0 {
            1 => "90",
            2 => "180",
            3 => "270",
            4 => "flipped",
            5 => "flipped-90",
            6 => "flipped-180",
            7 => "flipped-270",
            _ => "normal",
        }
    }
    pub fn from_config_name(s: &str) -> Transform {
        Transform(match s {
            "90" => 1,
            "180" => 2,
            "270" => 3,
            "flipped" => 4,
            "flipped-90" => 5,
            "flipped-180" => 6,
            "flipped-270" => 7,
            _ => 0,
        })
    }
}

/// A mode a screen offers.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Mode {
    pub w: i32,
    pub h: i32,
    /// Millihertz.
    pub refresh: i32,
    pub preferred: bool,
}

impl Mode {
    pub fn hz(&self) -> i64 {
        (f64::from(self.refresh) / 1000.0).round() as i64
    }
    /// What hecate's config writes for it: `2560x1440@143.912`.
    pub fn config_value(&self) -> String {
        format!("{}x{}@{:.3}", self.w, self.h, f64::from(self.refresh) / 1000.0)
    }
}

/// Variable refresh as the config says it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum Vrr {
    #[default]
    Off,
    On,
    Fullscreen,
}

impl Vrr {
    pub fn config_name(self) -> &'static str {
        match self {
            Vrr::Off => "off",
            Vrr::On => "on",
            Vrr::Fullscreen => "fullscreen",
        }
    }
    pub fn from_config_name(s: &str) -> Option<Vrr> {
        match s {
            "off" => Some(Vrr::Off),
            "on" => Some(Vrr::On),
            "fullscreen" => Some(Vrr::Fullscreen),
            _ => None,
        }
    }
}

/// How a mirror shows its source.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum Picture {
    /// Whole, as large as it goes, black bars where the shapes differ.
    #[default]
    Fit,
    Stretch,
}

/// One screen: what it is and how it is set.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Screen {
    /// The connector (`DP-1`).
    pub name: String,
    pub make: String,
    pub model: String,
    pub serial: String,
    /// Millimetres, (0, 0) when the screen doesn't say.
    pub physical: (i32, i32),
    pub modes: Vec<Mode>,
    pub enabled: bool,
    /// Index into `modes`.
    pub mode: Option<usize>,
    pub x: i32,
    pub y: i32,
    pub scale: f64,
    pub transform: Transform,
    pub vrr: Vrr,
    pub vrr_supported: bool,
    pub focus_at_startup: bool,
    /// The screen whose picture it shows.
    pub mirror: Option<String>,
    pub picture: Picture,
}

impl Screen {
    /// The mode it runs, else its preferred one, else the first.
    pub fn current_mode(&self) -> Option<&Mode> {
        self.mode
            .and_then(|i| self.modes.get(i))
            .or_else(|| self.modes.iter().find(|m| m.preferred))
            .or_else(|| self.modes.first())
    }

    /// Its size in the layout: the mode over the scale, turned.
    pub fn logical_size(&self) -> (f64, f64) {
        let (w, h) = self
            .current_mode()
            .map_or((1920.0, 1080.0), |m| (f64::from(m.w), f64::from(m.h)));
        let s = if self.scale > 0.0 { self.scale } else { 1.0 };
        let (w, h) = ((w / s).round(), (h / s).round());
        if self.transform.sideways() { (h, w) } else { (w, h) }
    }

    pub fn in_layout(&self) -> bool {
        self.enabled && self.mirror.is_none()
    }

    pub fn rect(&self) -> Rect {
        let (w, h) = self.logical_size();
        Rect::new(f64::from(self.x), f64::from(self.y), w, h)
    }

    /// The make and model, as people call the screen.
    pub fn product(&self) -> String {
        let s = format!("{} {}", self.make, self.model);
        let s = s.trim();
        if s.is_empty() {
            self.name.clone()
        } else {
            s.to_owned()
        }
    }

    /// Pixels per inch along the width, when the screen gives its size.
    pub fn ppi(&self) -> Option<i64> {
        let m = self.current_mode()?;
        let (pw, _) = self.physical;
        if pw <= 0 {
            return None;
        }
        Some((f64::from(m.w) / (f64::from(pw) / 25.4)).round() as i64)
    }

    /// Sizes it offers, largest first, each once.
    pub fn sizes(&self) -> Vec<(i32, i32)> {
        let mut v: Vec<(i32, i32)> = self.modes.iter().map(|m| (m.w, m.h)).collect();
        v.sort_by(|a, b| {
            (i64::from(b.0) * i64::from(b.1))
                .cmp(&(i64::from(a.0) * i64::from(a.1)))
                .then(b.0.cmp(&a.0))
        });
        v.dedup();
        v
    }

    /// The modes of one size, fastest first.
    pub fn rates(&self, size: (i32, i32)) -> Vec<usize> {
        let mut v: Vec<usize> = (0..self.modes.len())
            .filter(|&i| (self.modes[i].w, self.modes[i].h) == size)
            .collect();
        v.sort_by(|&a, &b| self.modes[b].refresh.cmp(&self.modes[a].refresh));
        // the same rate twice (two timings) is one choice
        v.dedup_by(|a, b| self.modes[*a].hz() == self.modes[*b].hz());
        v
    }
}

/// The screens of the layout, by index into `screens`.
pub fn layout_indices(screens: &[Screen]) -> Vec<usize> {
    (0..screens.len()).filter(|&i| screens[i].in_layout()).collect()
}

/// Where each screen is drawn, in logical coordinates: layout screens where they are, the
/// others on the shelf right of the layout.
pub fn arrange(screens: &[Screen]) -> Vec<Rect> {
    let mut out: Vec<Rect> = screens.iter().map(Screen::rect).collect();
    let bounds = layout_indices(screens)
        .into_iter()
        .map(|i| out[i])
        .reduce(|a, b| a.union(&b))
        .unwrap_or(Rect::new(0.0, 0.0, 0.0, 0.0));
    let gap = shelf_gap(screens);
    let mut x = bounds.right() + gap;
    for (i, s) in screens.iter().enumerate() {
        if s.in_layout() {
            continue;
        }
        let (w, h) = s.logical_size();
        out[i] = Rect::new(x, bounds.y, w, h);
        x += w + gap;
    }
    out
}

/// The space between the layout and the shelf: a fifth of a typical screen.
pub fn shelf_gap(screens: &[Screen]) -> f64 {
    let widest = screens.iter().map(|s| s.logical_size().0).fold(0.0_f64, f64::max);
    (widest / 5.0).max(200.0)
}

/// The screen in `dir` (h j k l as -x +y -y +x) of `from`, nearest by centre, among `rects`.
pub fn neighbour(rects: &[Rect], from: usize, dir: (i32, i32)) -> Option<usize> {
    let (cx, cy) = rects.get(from)?.center();
    let mut best: Option<(f64, usize)> = None;
    for (i, r) in rects.iter().enumerate() {
        if i == from {
            continue;
        }
        let (x, y) = r.center();
        let (dx, dy) = (x - cx, y - cy);
        let along = dx * f64::from(dir.0) + dy * f64::from(dir.1);
        if along <= EPS {
            continue;
        }
        let across = (dx * f64::from(dir.1)).abs() + (dy * f64::from(dir.0)).abs();
        // only what lies that way, not off to the side
        if along * 2.0 < across {
            continue;
        }
        // straight ahead counts more than off to the side
        let score = along + 2.0 * across;
        if best.is_none_or(|(b, _)| score < b) {
            best = Some((score, i));
        }
    }
    best.map(|(_, i)| i)
}

/// Positions where `size` touches `o` along a whole corner: beside, above or below it, with
/// one of its edges lined up.
fn attach_points(o: &Rect, w: f64, h: f64) -> [(f64, f64); 8] {
    [
        (o.right(), o.y),
        (o.right(), o.bottom() - h),
        (o.x - w, o.y),
        (o.x - w, o.bottom() - h),
        (o.x, o.y - h),
        (o.right() - w, o.y - h),
        (o.x, o.bottom()),
        (o.right() - w, o.bottom()),
    ]
}

/// The other layout rectangles, without `skip`.
fn others(screens: &[Screen], skip: usize) -> Vec<Rect> {
    layout_indices(screens)
        .into_iter()
        .filter(|&i| i != skip)
        .map(|i| screens[i].rect())
        .collect()
}

fn free(r: &Rect, others: &[Rect]) -> bool {
    others.iter().all(|o| r.overlap(o) <= 0.0)
}

/// Shift+h j k l: the next place in that direction where the screen touches another one with
/// an edge lined up and overlaps none. None when there is no such place (or no other screen).
pub fn hop(screens: &[Screen], idx: usize, dir: (i32, i32)) -> Option<(i32, i32)> {
    let s = screens.get(idx)?;
    let others = others(screens, idx);
    let (w, h) = s.logical_size();
    let (cx, cy) = (f64::from(s.x), f64::from(s.y));
    // Staying on the same row (or column) wins: the nearest such place. Else the nearest
    // place counting a step aside double.
    let mut straight: Option<(f64, (f64, f64))> = None;
    let mut aside: Option<(f64, (f64, f64))> = None;
    for o in &others {
        for (x, y) in attach_points(o, w, h) {
            let r = Rect::new(x, y, w, h);
            if !free(&r, &others) {
                continue;
            }
            let (dx, dy) = (x - cx, y - cy);
            let along = dx * f64::from(dir.0) + dy * f64::from(dir.1);
            if along <= EPS {
                continue;
            }
            let across = (dx * f64::from(dir.1)).abs() + (dy * f64::from(dir.0)).abs();
            let (slot, score) = if across <= EPS {
                (&mut straight, along)
            } else {
                (&mut aside, along + 2.0 * across)
            };
            if slot.is_none_or(|(b, _)| score < b) {
                *slot = Some((score, (x, y)));
            }
        }
    }
    straight
        .or(aside)
        .map(|(_, (x, y))| (x.round() as i32, y.round() as i32))
}

/// A snapped place while dragging, and the line it snapped to (for the gold line).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Snap {
    pub x: f64,
    pub y: f64,
    /// A vertical line at x (from y0 to y1) or a horizontal one at y.
    pub line: Option<SnapLine>,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum SnapLine {
    Vertical { x: f64, y0: f64, y1: f64 },
    Horizontal { y: f64, x0: f64, x1: f64 },
}

/// Where a dragged rectangle goes: within `threshold` of an edge of another, it sits on it.
pub fn snap(r: Rect, others: &[Rect], threshold: f64) -> Snap {
    // (distance, place)
    let mut best_x: Option<(f64, f64)> = None;
    let mut best_y: Option<(f64, f64)> = None;
    for o in others {
        for x in [o.right(), o.x - r.w, o.x, o.right() - r.w] {
            let d = (x - r.x).abs();
            if d <= threshold && best_x.is_none_or(|(b, _)| d < b) {
                best_x = Some((d, x));
            }
        }
        for y in [o.bottom(), o.y - r.h, o.y, o.bottom() - r.h] {
            let d = (y - r.y).abs();
            if d <= threshold && best_y.is_none_or(|(b, _)| d < b) {
                best_y = Some((d, y));
            }
        }
    }
    let x = best_x.map_or(r.x, |(_, x)| x);
    let y = best_y.map_or(r.y, |(_, y)| y);
    // The line drawn is the edge it now sits against: a side when it is beside another
    // screen, else a top or bottom.
    let placed = Rect::new(x, y, r.w, r.h);
    let line = others.iter().find_map(|o| {
        if !placed.touches(o) {
            return None;
        }
        let side = (placed.right() - o.x).abs() < EPS || (o.right() - placed.x).abs() < EPS;
        if side {
            let lx = if (placed.right() - o.x).abs() < EPS {
                o.x
            } else {
                o.right()
            };
            Some(SnapLine::Vertical {
                x: lx,
                y0: placed.y.min(o.y),
                y1: placed.bottom().max(o.bottom()),
            })
        } else {
            let ly = if (placed.bottom() - o.y).abs() < EPS {
                o.y
            } else {
                o.bottom()
            };
            Some(SnapLine::Horizontal {
                y: ly,
                x0: placed.x.min(o.x),
                x1: placed.right().max(o.right()),
            })
        }
    });
    Snap { x, y, line }
}

/// After a drop: a screen that overlaps another or touches none is put on the nearest free
/// place against an edge. The rest stay where they are.
pub fn settle(screens: &mut [Screen], idx: usize) {
    let Some(s) = screens.get(idx) else {
        return;
    };
    if !s.in_layout() {
        return;
    }
    let others = others(screens, idx);
    if others.is_empty() {
        return;
    }
    let r = s.rect();
    if free(&r, &others) && others.iter().any(|o| r.touches(o)) {
        return;
    }
    let (w, h) = (r.w, r.h);
    let mut best: Option<(f64, (f64, f64))> = None;
    for o in &others {
        // along every side, at the nearest point to where it was dropped
        let cands = [
            (o.right(), r.y.clamp(o.y - h + 1.0, o.bottom() - 1.0)),
            (o.x - w, r.y.clamp(o.y - h + 1.0, o.bottom() - 1.0)),
            (r.x.clamp(o.x - w + 1.0, o.right() - 1.0), o.y - h),
            (r.x.clamp(o.x - w + 1.0, o.right() - 1.0), o.bottom()),
        ];
        for (x, y) in cands.into_iter().chain(attach_points(o, w, h)) {
            let c = Rect::new(x, y, w, h);
            if !free(&c, &others) {
                continue;
            }
            let d = (x - r.x).hypot(y - r.y);
            if best.is_none_or(|(b, _)| d < b) {
                best = Some((d, (x, y)));
            }
        }
    }
    if let Some((_, (x, y))) = best {
        let s = &mut screens[idx];
        s.x = x.round() as i32;
        s.y = y.round() as i32;
    }
}

/// After a screen changed size (mode, scale, rotation): the screens it now overlaps move out
/// of its way, each along the side it was on.
pub fn make_room(screens: &mut [Screen], idx: usize) {
    if !screens.get(idx).is_some_and(Screen::in_layout) {
        return;
    }
    for _ in 0..screens.len() {
        let mut moved = false;
        for i in layout_indices(screens) {
            if i == idx {
                continue;
            }
            let fixed = screens[idx].rect();
            let r = screens[i].rect();
            if r.overlap(&fixed) <= 0.0 {
                continue;
            }
            let (cx, cy) = r.center();
            let (fx, fy) = fixed.center();
            let (dx, dy) = (cx - fx, cy - fy);
            let s = &mut screens[i];
            if dx.abs() * fixed.h >= dy.abs() * fixed.w {
                s.x = if dx >= 0.0 { fixed.right() } else { fixed.x - r.w }.round() as i32;
            } else {
                s.y = if dy >= 0.0 { fixed.bottom() } else { fixed.y - r.h }.round() as i32;
            }
            moved = true;
        }
        if !moved {
            break;
        }
    }
}

/// Moves the layout so its top left corner is at 0, 0.
pub fn normalize(screens: &mut [Screen]) {
    let idx = layout_indices(screens);
    let (Some(min_x), Some(min_y)) = (
        idx.iter().map(|&i| screens[i].x).min(),
        idx.iter().map(|&i| screens[i].y).min(),
    ) else {
        return;
    };
    if min_x == 0 && min_y == 0 {
        return;
    }
    for i in idx {
        screens[i].x -= min_x;
        screens[i].y -= min_y;
    }
}

/// A place for a screen that joins the layout: right of it, along the top.
pub fn place_at_end(screens: &mut [Screen], idx: usize) {
    let right = others(screens, idx)
        .iter()
        .map(|r| r.right())
        .fold(None, |a: Option<f64>, b| Some(a.map_or(b, |a| a.max(b))));
    let top = others(screens, idx)
        .iter()
        .map(|r| r.y)
        .fold(None, |a: Option<f64>, b| Some(a.map_or(b, |a| a.min(b))));
    if let Some(s) = screens.get_mut(idx) {
        s.x = right.unwrap_or(0.0).round() as i32;
        s.y = top.unwrap_or(0.0).round() as i32;
    }
}

/// What is wrong with a layout before it is applied, in words; None when it can go.
pub fn problem(screens: &[Screen]) -> Option<String> {
    let idx = layout_indices(screens);
    if idx.is_empty() {
        return Some("at least one screen has to show a desktop of its own".into());
    }
    for (n, &a) in idx.iter().enumerate() {
        for &b in &idx[n + 1..] {
            if screens[a].rect().overlap(&screens[b].rect()) > 0.0 {
                return Some(format!("{} and {} overlap", screens[a].name, screens[b].name));
            }
        }
    }
    for s in screens {
        if let Some(src) = &s.mirror {
            match screens.iter().find(|o| &o.name == src) {
                None => return Some(format!("{} mirrors {src}, which isn't plugged in", s.name)),
                Some(o) if !o.in_layout() => {
                    return Some(format!(
                        "{} mirrors {src}, which has no desktop of its own",
                        s.name
                    ));
                }
                Some(_) => {}
            }
        }
    }
    None
}
