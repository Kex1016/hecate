//! **Orrery**, Settings › displays: the screens drawn to scale as tiles you drag (they snap to
//! edges; one dropped on another mirrors it), and the selected screen's mode, refresh, scale,
//! rotation, variable refresh, enabled and focus at startup as rows.
//!
//! Nothing changes while you edit: the page keeps a **draft**. Enter applies it, then asks
//! "keep these settings?" for 15 seconds; no answer goes back, so a mode the screen can't
//! show never strands you. How it goes:
//!
//! - **Apply**: geometry (enabled, mode, position, scale, rotation) through
//!   wlr-output-management in one configuration, tested first ([`wlr`]); mirrors, variable
//!   refresh and focus at startup through hecate's IPC (`mirror`, `set`). All of them are
//!   runtime overrides under `outputs.<name>`. Before anything is sent, the paths it will set
//!   and the screens as they were go to a **pending file** in `$XDG_RUNTIME_DIR`, so a shell
//!   that dies in the 15 seconds goes back when it starts again ([`recover`]).
//! - **Keep**: `output_profiles save`. hecate keeps the screens as they are as the profile of
//!   the monitors connected now (by make, model and serial, in
//!   `$XDG_STATE_HOME/hecate/outputs.toml`) and drops the overrides it now holds. That profile
//!   wins over the Nix config whenever these monitors are plugged in.
//! - **Go back**: `unset` every path the apply set, then, if the screens still differ from
//!   before (an override someone else had set at one of those paths), apply the old state.
//! - **Reset to the Nix defaults**: `output_profiles reset` (and the old displays page's
//!   `outputs.*` lines in `shell.toml`, if there are any).
//!
//! hecate-greetd reads the same state file through the shell's sync, so the login screen
//! lays the same profile over the same monitors.

pub mod layout;
pub mod view;
pub mod wlr;

#[cfg(test)]
mod tests;

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::time::{Duration, Instant};

use haiiro_iced::Ink;
use haiiro_iced::iced::Task;
use haiiro_iced::iced::keyboard::{
    Key,
    key::{Named, Physical},
};
use hecate_ipc::{MirrorScaling, OutputProfiles, OutputProfilesStatus, Payload, Request, Unset};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::core::arm::Arm;

#[cfg(test)]
use layout::{Mode, Transform};
use layout::{Picture, Rect, Screen, SnapLine, Vrr};

/// How long "keep these settings?" waits before it goes back.
pub const KEEP_FOR: Duration = Duration::from_secs(15);
/// A screen that changes its mode is dark for a while: no yes before it can show the question.
const SETTLE: Duration = Duration::from_secs(2);
/// How long the identify labels stay up.
pub const IDENTIFY_FOR: Duration = Duration::from_millis(2500);
/// Scales offered: whole steps keep the pixels square.
pub const SCALES: &[f64] = &[1.0, 1.25, 1.5, 2.0, 3.0];
/// Within this many canvas pixels of an edge, a dragged tile snaps to it.
pub const SNAP_PX: f64 = 16.0;

/// A row of the selected screen.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Field {
    Mode,
    Refresh,
    Scale,
    Rotation,
    Vrr,
    Enabled,
    Focus,
    Mirror,
    Picture,
}

/// The canvas's mapping from logical coordinates to its own pixels.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Fit {
    pub scale: f64,
    pub ox: f64,
    pub oy: f64,
}

impl Fit {
    /// Fits `bounds` into a `w` × `h` canvas with `pad` pixels around it, at most 1/4 size.
    pub fn new(bounds: Rect, w: f64, h: f64, pad: f64) -> Fit {
        let bw = bounds.w.max(1.0);
        let bh = bounds.h.max(1.0);
        let scale = ((w - 2.0 * pad) / bw)
            .min((h - 2.0 * pad) / bh)
            .clamp(0.005, 0.25);
        let ox = (w - bw * scale) / 2.0 - bounds.x * scale;
        let oy = (h - bh * scale) / 2.0 - bounds.y * scale;
        Fit { scale, ox, oy }
    }
    pub fn to_canvas(self, x: f64, y: f64) -> (f64, f64) {
        (self.ox + x * self.scale, self.oy + y * self.scale)
    }
    pub fn to_logical(self, x: f64, y: f64) -> (f64, f64) {
        ((x - self.ox) / self.scale, (y - self.oy) / self.scale)
    }
    pub fn rect(&self, r: &Rect) -> Rect {
        let (x, y) = self.to_canvas(r.x, r.y);
        Rect::new(x, y, r.w * self.scale, r.h * self.scale)
    }
}

/// A tile being dragged.
#[derive(Debug, Clone, PartialEq)]
pub struct Drag {
    pub idx: usize,
    /// Where in the tile it was grabbed (logical, from its top left).
    pub grab: (f64, f64),
    /// Where the tile is now (logical).
    pub rect: Rect,
    /// The canvas mapping when the drag began, kept so the tiles don't rescale under the
    /// pointer.
    pub fit: Fit,
    pub line: Option<SnapLine>,
    /// The tile under the pointer: let go here and it mirrors that one.
    pub onto: Option<usize>,
    pub moved: bool,
}

/// What the page shows of hecate's profiles.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Desk {
    /// The state file is on.
    pub file: bool,
    /// The monitors connected now have a profile.
    pub remembered: bool,
    pub error: Option<String>,
}

/// An applied draft waiting for "keep".
#[derive(Debug, Clone, PartialEq)]
pub struct Pending {
    pub before: Vec<Screen>,
    pub paths: Vec<String>,
    pub started: Instant,
    pub deadline: Instant,
    pub generation: u64,
    /// Answered (keep or back) and waiting for hecate.
    pub answered: bool,
}

/// What the page knows of the screens.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Snapshot {
    pub screens: Vec<Screen>,
    pub desk: Desk,
    pub focused: Option<String>,
}

#[derive(Debug, Clone)]
pub enum Msg {
    Loaded(Result<Snapshot, String>),
    /// The pointer over the canvas, in logical coordinates, with the canvas mapping.
    Move(f64, f64, Fit),
    Press,
    Release,
    Exit,
    Select(usize),
    Apply,
    Applied(Result<(), String>),
    Tick,
    Deadline(u64),
    /// "keep these settings?" is on screen, for the change of this number.
    Drawn(u64),
    Keep,
    Back,
    Kept(Result<OutputProfilesStatus, String>),
    Reverted(Result<(), String>),
    Reset,
    ResetDone(Result<(), String>),
    Identify,
    IdentifyEnd(u64),
    Recovered(Option<String>),
}

#[derive(Debug, Default)]
pub struct Orrery {
    /// The screens as hecate has them.
    pub screens: Vec<Screen>,
    /// The screens as the page has them; Enter applies the difference.
    pub draft: Vec<Screen>,
    pub selected: usize,
    pub desk: Desk,
    pub loaded: bool,
    pub loading: bool,
    /// A line under the canvas: what just happened or what is wrong.
    pub note: Option<(String, Ink)>,
    pub drag: Option<Drag>,
    pointer: Option<(f64, f64, Fit)>,
    pub pending: Option<Pending>,
    /// Until when "keep these settings?" takes no yes.
    arm: Arm,
    pub busy: bool,
    generation: u64,
    pub identify: Option<u64>,
    /// "reset to the Nix defaults" was pressed once; a second press within 4 s does it.
    reset_armed: Option<Instant>,
}

impl Orrery {
    // ── reading ──────────────────────────────────────────────────────────────────────

    pub fn load(&mut self) -> Task<Msg> {
        if self.loading || self.pending.is_some() {
            return Task::none();
        }
        self.loading = true;
        Task::perform(
            async {
                crate::services::hub::runtime()
                    .spawn(snapshot())
                    .await
                    .unwrap_or_else(|e| Err(e.to_string()))
            },
            Msg::Loaded,
        )
    }

    fn loaded(&mut self, snap: Result<Snapshot, String>) {
        self.loading = false;
        match snap {
            Ok(snap) => {
                let edited = self.draft != self.screens;
                let same_set = names(&snap.screens) == names(&self.screens);
                let selected = self.draft.get(self.selected).map(|s| s.name.clone());
                self.screens = snap.screens;
                if !edited || !same_set || self.draft.is_empty() {
                    // a drag knows its screen by its place in the draft
                    if names(&self.draft) != names(&self.screens) {
                        self.drag = None;
                    }
                    self.draft = self.screens.clone();
                }
                self.desk = snap.desk;
                self.selected = selected
                    .or(snap.focused)
                    .and_then(|n| self.draft.iter().position(|s| s.name == n))
                    .unwrap_or(0);
                self.loaded = true;
            }
            Err(e) => {
                self.note = Some((format!("couldn't read the screens: {e}"), Ink::Love));
                self.loaded = true;
            }
        }
    }

    pub fn edited(&self) -> bool {
        self.draft != self.screens
    }

    pub fn selected(&self) -> Option<&Screen> {
        self.draft.get(self.selected)
    }

    /// Number shown on a tile and on the identify label: 1-based, in the page's order.
    pub fn number_of(&self, name: &str) -> Option<usize> {
        self.draft.iter().position(|s| s.name == name).map(|i| i + 1)
    }

    // ── editing the draft ────────────────────────────────────────────────────────────

    fn edit(&mut self, f: impl FnOnce(&mut Orrery)) {
        if self.pending.is_some() || self.busy {
            return;
        }
        f(self);
        self.note = None;
        self.reset_armed = None;
    }

    /// h j k l: the screen in that direction.
    pub fn pick_dir(&mut self, dir: (i32, i32)) {
        let rects = layout::arrange(&self.draft);
        if let Some(i) = layout::neighbour(&rects, self.selected, dir) {
            self.selected = i;
        }
    }

    /// Shift+h j k l: the selected screen hops to the next place in that direction.
    pub fn hop(&mut self, dir: (i32, i32)) {
        self.edit(|o| {
            let i = o.selected;
            if !o.draft.get(i).is_some_and(Screen::in_layout) {
                return;
            }
            if let Some((x, y)) = layout::hop(&o.draft, i, dir) {
                o.draft[i].x = x;
                o.draft[i].y = y;
                layout::normalize(&mut o.draft);
            }
        });
    }

    /// m: mirror the next screen, round to none (its own desktop again).
    pub fn cycle_mirror(&mut self) {
        self.edit(|o| {
            let i = o.selected;
            let sources = o.sources(i);
            let Some(s) = o.draft.get(i) else {
                return;
            };
            let at = s
                .mirror
                .as_ref()
                .and_then(|m| sources.iter().position(|n| n == m));
            let next = match at {
                None => sources.first().cloned(),
                Some(k) => sources.get(k + 1).cloned(),
            };
            o.set_mirror(i, next);
        });
    }

    /// The screens `i` can mirror: those with a desktop of their own.
    pub fn sources(&self, i: usize) -> Vec<String> {
        self.draft
            .iter()
            .enumerate()
            .filter(|(k, s)| *k != i && s.in_layout())
            .map(|(_, s)| s.name.clone())
            .collect()
    }

    fn set_mirror(&mut self, i: usize, source: Option<String>) {
        let Some(s) = self.draft.get_mut(i) else {
            return;
        };
        let was = s.mirror.is_some();
        s.mirror = source.clone();
        if source.is_some() {
            s.enabled = true;
            s.focus_at_startup = false;
        } else if was {
            layout::place_at_end(&mut self.draft, i);
            layout::settle(&mut self.draft, i);
        }
        layout::normalize(&mut self.draft);
    }

    /// ← → on a spin row.
    pub fn step(&mut self, field: Field, dir: i32) {
        self.edit(|o| {
            let i = o.selected;
            let Some(s) = o.draft.get(i).cloned() else {
                return;
            };
            match field {
                Field::Mode => {
                    let sizes = s.sizes();
                    if sizes.is_empty() {
                        return;
                    }
                    let cur = s.current_mode().map(|m| (m.w, m.h));
                    let at = cur.and_then(|c| sizes.iter().position(|z| *z == c)).unwrap_or(0) as i32;
                    let next = (at + dir).clamp(0, sizes.len() as i32 - 1) as usize;
                    if let Some(size) = sizes.get(next) {
                        // the fastest rate of that size
                        let rate = s.current_mode().map_or(0, |m| m.hz());
                        let rates = s.rates(*size);
                        let pick = rates
                            .iter()
                            .copied()
                            .find(|&k| s.modes[k].hz() == rate)
                            .or_else(|| rates.first().copied());
                        o.draft[i].mode = pick;
                    }
                }
                Field::Refresh => {
                    let Some(m) = s.current_mode() else {
                        return;
                    };
                    let rates = s.rates((m.w, m.h));
                    let at = rates.iter().position(|&k| s.modes[k].hz() == m.hz()).unwrap_or(0) as i32;
                    // → goes to a slower rate, down the list as it reads
                    let next = (at + dir).clamp(0, rates.len() as i32 - 1) as usize;
                    o.draft[i].mode = rates.get(next).copied();
                }
                Field::Scale => {
                    let at = SCALES
                        .iter()
                        .position(|v| (v - s.scale).abs() < 0.01)
                        .map_or_else(
                            || SCALES.iter().filter(|v| **v < s.scale).count() as i32 - i32::from(dir > 0),
                            |k| k as i32,
                        );
                    let next = (at + dir).clamp(0, SCALES.len() as i32 - 1) as usize;
                    o.draft[i].scale = SCALES[next];
                }
                Field::Mirror => {
                    let mut choices: Vec<Option<String>> = vec![None];
                    choices.extend(o.sources(i).into_iter().map(Some));
                    let at = choices.iter().position(|c| *c == s.mirror).unwrap_or(0) as i32;
                    let next = (at + dir).clamp(0, choices.len() as i32 - 1) as usize;
                    let pick = choices[next].clone();
                    o.set_mirror(i, pick);
                    return;
                }
                _ => return,
            }
            layout::make_room(&mut o.draft, i);
            layout::normalize(&mut o.draft);
        });
    }

    /// A segment of a row.
    pub fn pick(&mut self, field: Field, index: usize) {
        self.edit(|o| {
            let i = o.selected;
            let Some(s) = o.draft.get_mut(i) else {
                return;
            };
            match field {
                Field::Rotation => {
                    s.transform = s.transform.with_degrees(index.min(3) as i32 * 90);
                }
                Field::Vrr => {
                    s.vrr = [Vrr::Off, Vrr::On, Vrr::Fullscreen][index.min(2)];
                    return;
                }
                Field::Picture => {
                    s.picture = if index == 0 {
                        Picture::Fit
                    } else {
                        Picture::Stretch
                    };
                    return;
                }
                _ => return,
            }
            layout::make_room(&mut o.draft, i);
            layout::normalize(&mut o.draft);
        });
    }

    /// Space on a toggle row.
    pub fn toggle(&mut self, field: Field) {
        self.edit(|o| {
            let i = o.selected;
            let Some(s) = o.draft.get(i).cloned() else {
                return;
            };
            match field {
                Field::Enabled => {
                    let on = !s.enabled;
                    o.draft[i].enabled = on;
                    if on {
                        if o.draft[i].mode.is_none() {
                            o.draft[i].mode = s
                                .modes
                                .iter()
                                .position(|m| m.preferred)
                                .or((!s.modes.is_empty()).then_some(0));
                        }
                        if s.mirror.is_none() {
                            layout::place_at_end(&mut o.draft, i);
                            layout::settle(&mut o.draft, i);
                        }
                    } else {
                        o.draft[i].focus_at_startup = false;
                        // what mirrored it has nothing to show
                        for k in 0..o.draft.len() {
                            if o.draft[k].mirror.as_deref() == Some(s.name.as_str()) {
                                o.set_mirror(k, None);
                            }
                        }
                    }
                    layout::normalize(&mut o.draft);
                }
                Field::Focus => {
                    let on = !s.focus_at_startup;
                    for (k, d) in o.draft.iter_mut().enumerate() {
                        d.focus_at_startup = on && k == i;
                    }
                }
                _ => {}
            }
        });
    }

    // ── the pointer on the canvas ────────────────────────────────────────────────────

    pub fn pointer_moved(&mut self, x: f64, y: f64, fit: Fit) {
        self.pointer = Some((x, y, fit));
        if self.pending.is_some() {
            return;
        }
        let draft = self.draft.clone();
        let Some(d) = self.drag.as_mut() else {
            return;
        };
        // the frozen mapping: the logical point under the pointer as the drag began to see it
        let (cx, cy) = fit.to_canvas(x, y);
        let (lx, ly) = d.fit.to_logical(cx, cy);
        let r = Rect::new(lx - d.grab.0, ly - d.grab.1, d.rect.w, d.rect.h);
        d.moved = true;
        let rects = layout::arrange(&draft);
        // over another screen with a desktop of its own: a drop mirrors it
        d.onto = (0..draft.len()).find(|&k| k != d.idx && draft[k].in_layout() && rects[k].contains(lx, ly));
        if d.onto.is_some() {
            d.rect = r;
            d.line = None;
            return;
        }
        let others: Vec<Rect> = layout::layout_indices(&draft)
            .into_iter()
            .filter(|&k| k != d.idx)
            .map(|k| rects[k])
            .collect();
        let snap = layout::snap(r, &others, SNAP_PX / d.fit.scale);
        d.rect = Rect::new(snap.x, snap.y, r.w, r.h);
        d.line = snap.line;
    }

    pub fn pressed(&mut self) {
        if self.pending.is_some() || self.busy {
            return;
        }
        let Some((x, y, fit)) = self.pointer else {
            return;
        };
        let rects = layout::arrange(&self.draft);
        // the topmost tile under the pointer: shelf tiles are drawn last
        let Some(i) = (0..self.draft.len()).rev().find(|&k| rects[k].contains(x, y)) else {
            return;
        };
        self.selected = i;
        self.drag = Some(Drag {
            idx: i,
            grab: (x - rects[i].x, y - rects[i].y),
            rect: rects[i],
            fit,
            line: None,
            onto: None,
            moved: false,
        });
    }

    pub fn released(&mut self) {
        let Some(d) = self.drag.take() else {
            return;
        };
        if !d.moved {
            return;
        }
        let i = d.idx;
        self.edit(|o| {
            if let Some(target) = d.onto {
                let name = o.draft[target].name.clone();
                o.set_mirror(i, Some(name));
                return;
            }
            let s = &mut o.draft[i];
            let joins = !s.in_layout();
            if joins {
                // dropped from the shelf: its own screen again, where it was let go
                s.mirror = None;
                if !s.enabled {
                    s.enabled = true;
                    if s.mode.is_none() {
                        s.mode = s
                            .modes
                            .iter()
                            .position(|m| m.preferred)
                            .or((!s.modes.is_empty()).then_some(0));
                    }
                }
            }
            let s = &mut o.draft[i];
            s.x = d.rect.x.round() as i32;
            s.y = d.rect.y.round() as i32;
            layout::settle(&mut o.draft, i);
            layout::normalize(&mut o.draft);
        });
    }

    // ── apply, keep, go back ─────────────────────────────────────────────────────────

    pub fn apply(&mut self) -> Task<Msg> {
        if self.pending.is_some() || self.busy {
            return Task::none();
        }
        if !self.edited() {
            self.note = Some(("nothing to apply: the screens are as shown".into(), Ink::Subtle));
            return Task::none();
        }
        if let Some(p) = layout::problem(&self.draft) {
            self.note = Some((format!("can't apply: {p}"), Ink::Love));
            return Task::none();
        }
        let plan = plan(&self.screens, &self.draft);
        let before = self.screens.clone();
        if let Err(e) = write_pending(&before, &plan.paths) {
            // no way to go back after a crash: don't start
            self.note = Some((format!("can't apply: {e}"), Ink::Love));
            return Task::none();
        }
        self.generation += 1;
        let now = Instant::now();
        self.pending = Some(Pending {
            before,
            paths: plan.paths.clone(),
            started: now,
            deadline: now + KEEP_FOR,
            generation: self.generation,
            answered: false,
        });
        self.busy = true;
        self.note = None;
        let generation = self.generation;
        Task::batch([
            Task::perform(on_runtime(execute(plan)), Msg::Applied),
            Task::perform(crate::panels::common::sleep(KEEP_FOR), move |_| {
                Msg::Deadline(generation)
            }),
        ])
    }

    fn applied(&mut self, r: Result<(), String>) -> Task<Msg> {
        self.busy = false;
        match r {
            Ok(()) => {
                // the timer runs from when the screens changed
                if let Some(p) = self.pending.as_mut() {
                    let now = Instant::now();
                    p.started = now;
                    p.deadline = now + KEEP_FOR;
                    self.generation += 1;
                    p.generation = self.generation;
                    self.arm.start();
                    let generation = self.generation;
                    return Task::perform(crate::panels::common::sleep(KEEP_FOR), move |_| {
                        Msg::Deadline(generation)
                    });
                }
                Task::none()
            }
            Err(e) => {
                self.note = Some((format!("couldn't apply: {e}; went back"), Ink::Love));
                self.back()
            }
        }
    }

    /// The screens have had time to show the new layout.
    fn settled(&self) -> bool {
        self.pending
            .as_ref()
            .is_some_and(|p| !self.busy && p.started.elapsed() >= SETTLE)
    }

    /// Whether the button may keep.
    pub fn may_keep(&self) -> bool {
        self.settled() && self.arm.may_click()
    }

    /// Whether this key may keep. Every key of the question goes through here, so that typing on
    /// answers nothing.
    pub(super) fn may_keep_by(&mut self, key: &Key, (physical, held): (Physical, bool)) -> bool {
        let answers = self.settled() && matches!(key, Key::Named(Named::Enter));
        let may = self.arm.answer(key, &physical, held, answers);
        // the window keeps the holds
        self.arm.release(&physical);
        answers && may.yes
    }

    /// Tests: the question has been on screen for long.
    #[cfg(test)]
    pub(super) fn seen_long_ago(&mut self) {
        self.arm.backdate();
    }

    /// The bar is on screen with the words of the question.
    fn drawn(&mut self, generation: u64) {
        if !self.busy && self.pending.as_ref().is_some_and(|p| p.generation == generation) {
            self.arm.drawn();
        }
    }

    /// Enter on the bar, or the button.
    pub fn keep(&mut self) -> Task<Msg> {
        let Some(p) = self.pending.as_mut() else {
            return Task::none();
        };
        if p.answered || self.busy {
            return Task::none();
        }
        p.answered = true;
        Task::perform(
            on_runtime(async {
                match crate::ipc::compositor::request(Request::OutputProfiles(OutputProfiles::Save)).await {
                    Ok(Payload::OutputProfiles(s)) => Ok(s),
                    Ok(_) => Err("hecate answered something else".into()),
                    Err(e) => Err(e),
                }
            }),
            Msg::Kept,
        )
    }

    fn kept(&mut self, r: Result<OutputProfilesStatus, String>) -> Task<Msg> {
        self.pending = None;
        clear_pending();
        self.note = Some(match r {
            Ok(s) => {
                self.desk = desk_of(&s);
                ("kept: remembered for these screens".to_owned(), Ink::Foam)
            }
            // the file is off: the overrides stay until hecate restarts
            Err(e) if e.contains("output_state") => (
                "kept until hecate restarts: the output state file is off".to_owned(),
                Ink::Gold,
            ),
            Err(e) => (format!("kept, but not remembered: {e}"), Ink::Gold),
        });
        self.load()
    }

    /// Esc, the button, or the 15 seconds ran out.
    pub fn back(&mut self) -> Task<Msg> {
        let Some(p) = self.pending.as_mut() else {
            return Task::none();
        };
        // a keep is on its way, or the apply hasn't landed yet (its own deadline starts when
        // it has): let it finish first
        if p.answered || self.busy {
            return Task::none();
        }
        p.answered = true;
        let (paths, before) = (p.paths.clone(), p.before.clone());
        Task::perform(on_runtime(revert(paths, before)), Msg::Reverted)
    }

    fn reverted(&mut self, r: Result<(), String>) -> Task<Msg> {
        self.pending = None;
        self.busy = false;
        clear_pending();
        self.drag = None;
        if let Err(e) = r {
            self.note = Some((format!("going back hit a snag: {e}"), Ink::Love));
        } else if self.note.is_none() {
            self.note = Some(("went back".into(), Ink::Subtle));
        }
        // the draft goes too: what is shown is what hecate has
        self.draft = self.screens.clone();
        self.load()
    }

    /// Seconds left on the bar, and the fraction gone.
    pub fn countdown(&self) -> Option<(u64, f32)> {
        let p = self.pending.as_ref()?;
        let now = Instant::now();
        let left = p.deadline.saturating_duration_since(now);
        let total = KEEP_FOR.as_secs_f32();
        Some((left.as_secs_f32().ceil() as u64, 1.0 - left.as_secs_f32() / total))
    }

    // ── reset, identify ──────────────────────────────────────────────────────────────

    /// Reset to the Nix defaults: asks for a second press first.
    pub fn reset(&mut self, hecate: &mut super::hecate::Settings) -> Task<Msg> {
        if self.pending.is_some() || self.busy {
            return Task::none();
        }
        let armed = self
            .reset_armed
            .is_some_and(|t| t.elapsed() < Duration::from_secs(4));
        if !armed {
            self.reset_armed = Some(Instant::now());
            self.note = Some((
                "press reset again to forget this desk's layout and use the Nix config's".into(),
                Ink::Gold,
            ));
            return Task::none();
        }
        self.reset_armed = None;
        self.busy = true;
        // the old displays page wrote outputs.<connector> into shell.toml: those were never
        // the Nix config's, so they go as well
        let names: Vec<String> = self.screens.iter().map(|s| s.name.clone()).collect();
        let stale: Vec<String> = hecate
            .edits
            .keys()
            .filter(|k| names.iter().any(|n| k.starts_with(&format!("outputs.{n}."))))
            .cloned()
            .collect();
        let mut reload = false;
        for k in stale {
            reload |= hecate.unset(&k);
        }
        Task::perform(
            on_runtime(async move {
                use crate::ipc::compositor::request;
                if reload {
                    let _ = request(Request::Reload).await;
                }
                request(Request::OutputProfiles(OutputProfiles::Reset { monitors: None }))
                    .await
                    .map(|_| ())
            }),
            Msg::ResetDone,
        )
    }

    pub fn identify(&mut self) -> Task<Msg> {
        self.generation += 1;
        let generation = self.generation;
        self.identify = Some(generation);
        Task::perform(crate::panels::common::sleep(IDENTIFY_FOR), move |_| {
            Msg::IdentifyEnd(generation)
        })
    }

    // ── messages ─────────────────────────────────────────────────────────────────────

    pub fn update(&mut self, msg: Msg, hecate: &mut super::hecate::Settings) -> Task<Msg> {
        match msg {
            Msg::Loaded(r) => {
                self.loaded(r);
                Task::none()
            }
            Msg::Move(x, y, fit) => {
                self.pointer_moved(x, y, fit);
                Task::none()
            }
            Msg::Press => {
                self.pressed();
                Task::none()
            }
            Msg::Release => {
                self.released();
                Task::none()
            }
            Msg::Exit => {
                self.pointer = None;
                Task::none()
            }
            Msg::Select(i) => {
                if self.pending.is_none() && i < self.draft.len() {
                    self.selected = i;
                }
                Task::none()
            }
            Msg::Apply => self.apply(),
            Msg::Applied(r) => self.applied(r),
            Msg::Tick => Task::none(),
            Msg::Deadline(g) => match &self.pending {
                Some(p) if p.generation == g && !p.answered => self.back(),
                _ => Task::none(),
            },
            Msg::Drawn(g) => {
                self.drawn(g);
                Task::none()
            }
            Msg::Keep if self.may_keep() => self.keep(),
            Msg::Keep => Task::none(),
            Msg::Back => self.back(),
            Msg::Kept(r) => self.kept(r),
            Msg::Reverted(r) => self.reverted(r),
            Msg::Reset => self.reset(hecate),
            Msg::ResetDone(r) => {
                self.busy = false;
                self.note = Some(match r {
                    Ok(()) => ("back to the Nix config's layout".into(), Ink::Foam),
                    Err(e) => (format!("couldn't reset: {e}"), Ink::Love),
                });
                self.draft = self.screens.clone();
                self.load()
            }
            Msg::Identify => self.identify(),
            Msg::IdentifyEnd(g) => {
                if self.identify == Some(g) {
                    self.identify = None;
                }
                Task::none()
            }
            Msg::Recovered(r) => {
                if let Some(e) = r {
                    self.note = Some((e, Ink::Gold));
                }
                self.load()
            }
        }
    }
}

fn names(screens: &[Screen]) -> Vec<&str> {
    screens.iter().map(|s| s.name.as_str()).collect()
}

/// Runs `fut` on the services' runtime (hecate's socket needs its reactor).
async fn on_runtime<T: Send + 'static>(
    fut: impl std::future::Future<Output = Result<T, String>> + Send + 'static,
) -> Result<T, String> {
    crate::services::hub::runtime()
        .spawn(fut)
        .await
        .unwrap_or_else(|e| Err(e.to_string()))
}

fn desk_of(s: &OutputProfilesStatus) -> Desk {
    Desk {
        file: s.path.is_some(),
        remembered: s.active,
        error: s.error.clone(),
    }
}

// ── reading the screens ──────────────────────────────────────────────────────────────

/// The heads from wlr-output-management, with what only hecate's IPC knows: mirrors, the
/// three-way variable refresh, focus at startup, which screen has focus and the profiles.
pub async fn snapshot() -> Result<Snapshot, String> {
    use crate::ipc::compositor::request;
    let heads = tokio::task::spawn_blocking(wlr::read)
        .await
        .map_err(|e| e.to_string())??;
    let outputs = match request(Request::Outputs).await {
        Ok(Payload::Outputs(m)) => m,
        _ => BTreeMap::new(),
    };
    let config = match request(Request::Get {
        path: "outputs".into(),
    })
    .await
    {
        Ok(Payload::Value(v)) => v,
        _ => Value::Null,
    };
    let desk = match request(Request::OutputProfiles(OutputProfiles::Status)).await {
        Ok(Payload::OutputProfiles(s)) => desk_of(&s),
        _ => Desk::default(),
    };
    let focused = outputs.values().find(|o| o.is_focused).map(|o| o.name.clone());
    Ok(Snapshot {
        screens: screens_from(&heads, &outputs, &config),
        desk,
        focused,
    })
}

/// Joins the heads with hecate's outputs and config into screens, sorted by connector.
pub fn screens_from(
    heads: &[wlr::Head],
    outputs: &BTreeMap<String, hecate_ipc::Output>,
    config: &Value,
) -> Vec<Screen> {
    let mut v: Vec<Screen> = heads
        .iter()
        .map(|h| {
            let out = outputs.get(&h.name);
            let cfg = config.get(&h.name);
            let vrr = cfg
                .and_then(|c| c.get("adaptive_sync"))
                .and_then(Value::as_str)
                .and_then(Vrr::from_config_name)
                .unwrap_or(if h.vrr == Some(true) { Vrr::On } else { Vrr::Off });
            let mirror = out.and_then(|o| o.mirror.as_ref());
            Screen {
                name: h.name.clone(),
                make: h.make.clone(),
                model: h.model.clone(),
                serial: h.serial.clone(),
                physical: h.physical,
                modes: h.modes.clone(),
                enabled: h.enabled,
                mode: h.current,
                x: h.x,
                y: h.y,
                scale: if h.scale > 0.0 { h.scale } else { 1.0 },
                transform: h.transform,
                vrr,
                vrr_supported: out.map_or(h.vrr.is_some(), |o| o.vrr_supported),
                focus_at_startup: cfg
                    .and_then(|c| c.get("focus_at_startup"))
                    .and_then(Value::as_bool)
                    .unwrap_or(false),
                mirror: mirror.map(|m| m.source.clone()),
                picture: match mirror.map(|m| m.scaling) {
                    Some(MirrorScaling::Stretch) => Picture::Stretch,
                    _ => Picture::Fit,
                },
            }
        })
        .collect();
    v.sort_by(|a, b| natural(&a.name, &b.name));
    v
}

/// `DP-2` before `DP-10`.
fn natural(a: &str, b: &str) -> std::cmp::Ordering {
    let split = |s: &str| {
        let i = s.trim_end_matches(|c: char| c.is_ascii_digit()).len();
        (s[..i].to_owned(), s[i..].parse::<u64>().unwrap_or(0))
    };
    split(a).cmp(&split(b)).then(a.cmp(b))
}

// ── the plan ─────────────────────────────────────────────────────────────────────────

/// What applying a draft sends, in order, and every override path it sets.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Plan {
    /// Screens that stop mirroring (before the layout changes, so they can take a place).
    pub unmirror: Vec<String>,
    pub wlr: Vec<wlr::Change>,
    /// (screen, source, picture).
    pub mirror: Vec<(String, String, Picture)>,
    /// `set` requests after the rest.
    pub sets: Vec<(String, Value)>,
    pub paths: Vec<String>,
}

impl Plan {
    pub fn is_empty(&self) -> bool {
        self.unmirror.is_empty() && self.wlr.is_empty() && self.mirror.is_empty() && self.sets.is_empty()
    }
}

/// The difference between the screens as they are and as they should be.
pub fn plan(now: &[Screen], want: &[Screen]) -> Plan {
    let mut p = Plan::default();
    let path = |p: &mut Plan, s: &str, key: &str| {
        let full = format!("outputs.{s}.{key}");
        if !p.paths.contains(&full) {
            p.paths.push(full);
        }
    };
    for d in want {
        let Some(c) = now.iter().find(|c| c.name == d.name) else {
            continue;
        };
        let n = d.name.as_str();
        if c.mirror.is_some() && d.mirror.is_none() {
            p.unmirror.push(d.name.clone());
            path(&mut p, n, "mirror");
            path(&mut p, n, "mirror_scaling");
        }
        let want_mode = d.current_mode().copied();
        let mode_changed = d.enabled && (want_mode != c.current_mode().copied() || !c.enabled);
        let place = d.in_layout();
        let pos_changed = place && ((d.x, d.y) != (c.x, c.y) || !c.in_layout());
        let scale_changed = place && ((d.scale - c.scale).abs() > 1e-6 || !c.enabled);
        let rot_changed = place && (d.transform != c.transform || !c.enabled);
        if d.enabled != c.enabled || mode_changed || pos_changed || scale_changed || rot_changed {
            let change = wlr::Change {
                name: d.name.clone(),
                enabled: d.enabled,
                mode: if mode_changed { want_mode } else { None },
                position: pos_changed.then_some((d.x, d.y)),
                transform: rot_changed.then_some(d.transform),
                scale: scale_changed.then_some(d.scale),
                vrr: None,
            };
            path(&mut p, n, "enable");
            if change.mode.is_some() {
                path(&mut p, n, "mode");
            }
            if change.position.is_some() {
                path(&mut p, n, "position");
            }
            if change.transform.is_some() {
                path(&mut p, n, "transform");
            }
            if change.scale.is_some() {
                path(&mut p, n, "scale");
            }
            p.wlr.push(change);
        }
        if let Some(src) = &d.mirror
            && (c.mirror.as_ref() != Some(src) || c.picture != d.picture)
        {
            p.mirror.push((d.name.clone(), src.clone(), d.picture));
            path(&mut p, n, "mirror");
            path(&mut p, n, "mirror_scaling");
        }
        if d.enabled && d.vrr != c.vrr {
            p.sets
                .push((format!("outputs.{n}.adaptive_sync"), json!(d.vrr.config_name())));
            path(&mut p, n, "adaptive_sync");
        }
        if d.focus_at_startup != c.focus_at_startup {
            p.sets
                .push((format!("outputs.{n}.focus_at_startup"), json!(d.focus_at_startup)));
            path(&mut p, n, "focus_at_startup");
        }
    }
    p
}

fn scaling(p: Picture) -> MirrorScaling {
    match p {
        Picture::Fit => MirrorScaling::Fit,
        Picture::Stretch => MirrorScaling::Stretch,
    }
}

/// Sends a plan. Stops at the first refusal (the caller goes back).
pub async fn execute(plan: Plan) -> Result<(), String> {
    use crate::ipc::compositor::request;
    for o in &plan.unmirror {
        request(Request::Mirror {
            output: o.clone(),
            source: None,
            scaling: None,
        })
        .await
        .map_err(|e| format!("{o}: {e}"))?;
    }
    if !plan.wlr.is_empty() {
        let changes = plan.wlr.clone();
        tokio::task::spawn_blocking(move || wlr::apply(&changes))
            .await
            .map_err(|e| e.to_string())??;
    }
    for (o, src, pic) in &plan.mirror {
        request(Request::Mirror {
            output: o.clone(),
            source: Some(src.clone()),
            scaling: Some(scaling(*pic)),
        })
        .await
        .map_err(|e| format!("{o}: {e}"))?;
    }
    for (path, value) in &plan.sets {
        request(Request::Set {
            path: path.clone(),
            value: value.clone(),
        })
        .await
        .map_err(|e| format!("{path}: {e}"))?;
    }
    Ok(())
}

/// Takes an apply back: its overrides go, and if the screens still aren't as they were (an
/// override someone else had set at one of those paths), the old state is applied.
pub async fn revert(paths: Vec<String>, before: Vec<Screen>) -> Result<(), String> {
    use crate::ipc::compositor::request;
    for p in &paths {
        // "no override at ..." is fine: the apply stopped before it
        let _ = request(Request::Unset(Unset::Path(p.clone()))).await;
    }
    let now = snapshot().await?;
    let fix = plan(&now.screens, &before);
    if fix.is_empty() {
        return Ok(());
    }
    tracing::info!("orrery: the screens differ from before after unset; applying the old state");
    execute(fix).await
}

// ── the pending file ─────────────────────────────────────────────────────────────────

#[derive(Debug, Serialize, Deserialize)]
struct PendingFile {
    /// hecate's socket when it was written: another hecate has none of these overrides.
    socket: Option<String>,
    paths: Vec<String>,
    before: Vec<Screen>,
}

/// `$XDG_RUNTIME_DIR/hecate-shell/orrery-pending.json` (`$HECATE_SHELL_ORRERY_PENDING` for
/// tests).
pub fn pending_path() -> PathBuf {
    if let Some(p) = std::env::var_os("HECATE_SHELL_ORRERY_PENDING").filter(|p| !p.is_empty()) {
        return PathBuf::from(p);
    }
    let run = std::env::var_os("XDG_RUNTIME_DIR")
        .filter(|p| !p.is_empty())
        .map_or_else(std::env::temp_dir, PathBuf::from);
    run.join("hecate-shell/orrery-pending.json")
}

fn write_pending(before: &[Screen], paths: &[String]) -> Result<(), String> {
    let path = pending_path();
    let file = PendingFile {
        socket: crate::ipc::compositor::socket(),
        paths: paths.to_vec(),
        before: before.to_vec(),
    };
    let text = serde_json::to_string(&file).map_err(|e| e.to_string())?;
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    }
    let tmp = path.with_extension("tmp");
    std::fs::write(&tmp, text).map_err(|e| format!("{}: {e}", tmp.display()))?;
    std::fs::rename(&tmp, &path).map_err(|e| format!("{}: {e}", path.display()))
}

fn clear_pending() {
    let _ = std::fs::remove_file(pending_path());
}

/// At start: an apply that was never answered (the shell died in the 15 seconds) goes back.
/// Returns what to say, if anything was taken back.
pub async fn recover() -> Option<String> {
    let path = pending_path();
    let text = tokio::fs::read_to_string(&path).await.ok()?;
    let _ = tokio::fs::remove_file(&path).await;
    let file: PendingFile = serde_json::from_str(&text).ok()?;
    if file.socket != crate::ipc::compositor::socket() {
        // hecate restarted since: its overrides went with it
        return None;
    }
    tracing::warn!("orrery: an unanswered display change from before the shell restarted goes back");
    Some(match revert(file.paths, file.before).await {
        Ok(()) => "an unanswered display change went back when the shell restarted".into(),
        Err(e) => format!("an unanswered display change couldn't go back: {e}"),
    })
}

pub fn recover_task() -> Task<Msg> {
    Task::perform(
        async {
            crate::services::hub::runtime()
                .spawn(recover())
                .await
                .ok()
                .flatten()
        },
        Msg::Recovered,
    )
}

// ── the rows ─────────────────────────────────────────────────────────────────────────

use super::items::{Control, Entry, Op, Setting};

fn row(field: Field, name: &str, ctl: Control) -> Setting {
    Setting::new(format!("orrery:{field:?}"), name, ctl, Op::Orrery(field))
}

fn info(id: &str, name: &str, text: &str) -> Setting {
    Setting::new(
        format!("orrery:{id}"),
        name,
        Control::Info {
            text: text.to_owned(),
        },
        Op::None,
    )
}

/// The rows of the selected screen.
pub fn rows(o: &Orrery) -> Vec<Entry> {
    let Some(s) = o.selected() else {
        return vec![Entry::Note {
            text: if o.loaded {
                "No screens reported by hecate.".into()
            } else {
                "reading the screens…".into()
            },
            ink: Ink::Subtle,
            code: true,
        }];
    };
    let mut out = Vec::new();
    let mut push = |s: Setting| out.push(Entry::Setting(Box::new(s)));
    if s.mirror.is_some() {
        let mut m = row(
            Field::Mirror,
            "mirrors",
            Control::Spin {
                text: s.mirror.clone().unwrap_or_else(|| "none".into()),
            },
        );
        m.desc = "drop it on empty space to make it its own screen again".into();
        push(m);
        let mut p = row(
            Field::Picture,
            "picture",
            Control::Segments {
                labels: vec!["fit, with bars".into(), "stretch".into()],
                selected: usize::from(s.picture == Picture::Stretch),
            },
        );
        p.desc = picture_note(o, s);
        push(p);
    }
    if s.enabled {
        push(mode_row(s));
        push(refresh_row(s));
    }
    if s.in_layout() {
        let mut sc = row(
            Field::Scale,
            "scale",
            Control::Spin {
                text: format!("{}×", super::items::fmt_num(s.scale)),
            },
        );
        sc.desc = "whole steps keep the pixels square; 1.25 and 1.5 are there if you must".into();
        push(sc);
        let mut r = row(
            Field::Rotation,
            "rotation",
            Control::Segments {
                labels: ["0", "90", "180", "270"].map(str::to_owned).to_vec(),
                selected: (s.transform.degrees() / 90) as usize,
            },
        );
        if s.transform.flipped() {
            r.desc = "flipped, as the config says".into();
        }
        push(r);
        if s.vrr_supported {
            let mut v = row(
                Field::Vrr,
                "variable refresh",
                Control::Segments {
                    labels: vec!["off".into(), "on".into(), "fullscreen only".into()],
                    selected: match s.vrr {
                        Vrr::Off => 0,
                        Vrr::On => 1,
                        Vrr::Fullscreen => 2,
                    },
                },
            );
            v.desc = "adaptive sync, for games".into();
            push(v);
        } else {
            push(info("vrr-none", "variable refresh", "this screen doesn't do it"));
        }
        push(info("hdr", "hdr", "not in hecate yet"));
    }
    push(row(
        Field::Enabled,
        "enabled",
        Control::Toggle {
            on: s.enabled,
            on_text: "on".into(),
            off_text: "off".into(),
        },
    ));
    if s.in_layout() {
        let mut f = row(
            Field::Focus,
            "focus at startup",
            Control::Toggle {
                on: s.focus_at_startup,
                on_text: "on".into(),
                off_text: "off".into(),
            },
        );
        f.desc = "the screen the first window and the pointer land on".into();
        push(f);
    }
    if o.pending.is_some() || o.busy {
        for e in &mut out {
            if let Entry::Setting(s) = e {
                s.enabled = false;
            }
        }
    }
    out
}

fn mode_row(s: &Screen) -> Setting {
    let cur = s.current_mode();
    let text = cur.map_or_else(|| "none".into(), |m| format!("{}×{}", m.w, m.h));
    let mut r = row(Field::Mode, "mode", Control::Spin { text });
    let sizes = s.sizes();
    let preferred = s.modes.iter().find(|m| m.preferred);
    r.desc = match (cur, preferred) {
        (_, _) if sizes.len() <= 1 => "the only size it offers".into(),
        (Some(c), Some(p)) if (c.w, c.h) != (p.w, p.h) => {
            format!("its own size is {}×{}; {} sizes offered", p.w, p.h, sizes.len())
        }
        _ => format!("its own size; {} offered", sizes.len()),
    };
    r
}

fn refresh_row(s: &Screen) -> Setting {
    let cur = s.current_mode();
    let text = cur.map_or_else(|| "–".into(), |m| format!("{} Hz", m.hz()));
    let mut r = row(Field::Refresh, "refresh", Control::Spin { text });
    if let Some(c) = cur {
        let others: Vec<String> = s
            .rates((c.w, c.h))
            .into_iter()
            .map(|k| s.modes[k].hz())
            .filter(|hz| *hz != c.hz())
            .map(|hz| hz.to_string())
            .collect();
        r.desc = if others.is_empty() {
            "the only rate at this size".into()
        } else {
            format!("{} also offered", others.join(", "))
        };
    }
    r
}

/// `2560×1440 shown on 3840×2160: exact 1.5×`.
fn picture_note(o: &Orrery, s: &Screen) -> String {
    let src = s
        .mirror
        .as_ref()
        .and_then(|n| o.draft.iter().find(|d| &d.name == n));
    let (Some(src), Some(m)) = (src, s.current_mode()) else {
        return String::new();
    };
    let Some(sm) = src.current_mode() else {
        return String::new();
    };
    let (sw, sh) = if src.transform.sideways() {
        (sm.h, sm.w)
    } else {
        (sm.w, sm.h)
    };
    let fx = f64::from(m.w) / f64::from(sw);
    let fy = f64::from(m.h) / f64::from(sh);
    let how = if (fx - fy).abs() < 0.005 {
        format!("exact {}×", super::items::fmt_num(fx))
    } else {
        match s.picture {
            Picture::Fit => format!("{}× with bars", super::items::fmt_num(fx.min(fy))),
            Picture::Stretch => "stretched out of shape".into(),
        }
    };
    format!("{sw}×{sh} shown on {}×{}: {how}", m.w, m.h)
}

/// The line above the rows: `DP-1 · LG 27GP850  serial … · 597×336 mm · 109 ppi`.
pub fn header(s: &Screen) -> (String, String) {
    let mut bits = Vec::new();
    if !s.serial.is_empty() {
        bits.push(format!("serial {}", s.serial));
    }
    if s.physical.0 > 0 && s.physical.1 > 0 {
        bits.push(format!("{}×{} mm", s.physical.0, s.physical.1));
    }
    if let Some(p) = s.ppi() {
        bits.push(format!("{p} ppi"));
    }
    if let Some(m) = &s.mirror {
        bits.insert(0, format!("mirroring {m}"));
    } else if !s.enabled {
        bits.insert(0, "off".into());
    }
    (format!("{} · {}", s.name, s.product()), bits.join(" · "))
}

/// What a tile says at its foot.
pub fn tile_foot(s: &Screen) -> String {
    if !s.enabled {
        return format!("{} · off", s.product());
    }
    if s.mirror.is_some() {
        return match s.picture {
            Picture::Fit => "mirror · fit, with bars".into(),
            Picture::Stretch => "mirror · stretched".into(),
        };
    }
    if s.transform.degrees() != 0 {
        return format!("rotated {}", s.transform.degrees());
    }
    match s.current_mode() {
        Some(m) => format!(
            "{}×{} @ {} · {}×",
            m.w,
            m.h,
            m.hz(),
            super::items::fmt_num(s.scale)
        ),
        None => String::new(),
    }
}

/// For tests and the harness: a screen with the modes hecate's headless backend offers.
#[cfg(test)]
pub fn test_screen(name: &str, w: i32, h: i32, x: i32, y: i32) -> Screen {
    Screen {
        name: name.into(),
        make: "hecate".into(),
        model: "headless".into(),
        serial: name.into(),
        physical: (0, 0),
        modes: vec![
            Mode {
                w,
                h,
                refresh: 60_000,
                preferred: true,
            },
            Mode {
                w,
                h,
                refresh: 144_000,
                preferred: false,
            },
            Mode {
                w: 1280,
                h: 720,
                refresh: 60_000,
                preferred: false,
            },
        ],
        enabled: true,
        mode: Some(0),
        x,
        y,
        scale: 1.0,
        transform: Transform::NORMAL,
        vrr: Vrr::Off,
        vrr_supported: true,
        focus_at_startup: false,
        mirror: None,
        picture: Picture::Fit,
    }
}
