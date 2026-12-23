//! The window menu: a right click on the frame, `window_menu` for the window in use, or an app
//! that asks for it on its own title bar.
//!
//! While it is out it has the pointer, and the keys that mean something in a menu; other binds
//! work and close it.

pub mod layout;
pub(crate) mod look;
mod render;
mod rows;

use smithay::desktop::Window;
use smithay::input::keyboard::Keysym;
use smithay::output::Output;
use smithay::utils::{IsAlive, Logical, Point, Rectangle};

use self::layout::{Block, Rect, SUB_WIDTH, Shape, WIDTH};
use self::look::Look;
use self::rows::{Row, Sub, What};
use crate::config::action::Action;
use crate::config::binds::BindValue;
use crate::config::keys::{BTN_LEFT, Modifiers};
use crate::input::touch::TouchSlot;
use crate::render::border;
use crate::state::State;
use crate::wm::{WindowExt, Wm};

/// The menu that is out, if any.
#[derive(Default)]
pub struct WindowMenu {
    open: Option<Menu>,
    /// The pointer was the menu's at the last look.
    took_pointer: bool,
    touches: Touches,
    /// What drawing keeps between frames (stable buffers and ids, for damage).
    cache: render::Cache,
}

/// What the menu hangs from.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Anchor {
    /// The pointer, where it was then (global).
    Pointer(Point<f64, Logical>),
    /// The window's label.
    Label,
}

struct Menu {
    window: Window,
    output: Output,
    from: Anchor,
    look: Look,
    /// The window's frame and its screen's usable part, which the layout was made for.
    frame: Rectangle<i32, Logical>,
    area: Rectangle<i32, Logical>,
    main: List,
    /// What a row opened beside the menu.
    beside: Option<(Sub, List)>,
    /// Where the pointer was at the last look: a still one doesn't fight the keys.
    pointer: Point<f64, Logical>,
}

/// One box of rows, where it is, and the row picked in it.
#[derive(Default)]
struct List {
    rows: Vec<Row>,
    at: Option<usize>,
    /// The first row in view.
    first: usize,
    block: Block,
}

/// The fingers and the pen the menu took. Theirs until they lift, also when the menu is gone by
/// then: no client saw them come down.
#[derive(Default)]
struct Touches {
    slots: Vec<TouchSlot>,
    tap: Option<Tap>,
    pen: bool,
}

/// The finger that picks: on lifting, so it can slide to another row first.
struct Tap {
    slot: TouchSlot,
    at: Point<f64, Logical>,
    /// It came down beside the menu.
    outside: bool,
}

impl List {
    fn new(rows: Vec<Row>) -> List {
        List {
            rows,
            ..Default::default()
        }
    }

    /// The next row that does something from `at`, `by` rows on, around the ends.
    fn step(&self, by: isize) -> Option<usize> {
        let n = self.rows.len() as isize;
        let start = match self.at {
            Some(i) => i as isize,
            None if by > 0 => -1,
            None => n,
        };
        (1..=n)
            .map(|k| (start + by * k).rem_euclid(n) as usize)
            .find(|i| self.rows[*i].what.is_some())
    }

    fn first_live(&self) -> Option<usize> {
        self.rows.iter().position(|r| r.what.is_some())
    }

    fn last_live(&self) -> Option<usize> {
        self.rows.iter().rposition(|r| r.what.is_some())
    }

    /// The next row that starts with `c`.
    fn jump(&self, c: char) -> Option<usize> {
        let n = self.rows.len();
        let start = self.at.map_or(0, |i| i + 1);
        (0..n)
            .map(|k| (start + k) % n)
            .find(|i| self.rows[*i].what.is_some() && self.rows[*i].text.starts_with(c))
    }

    /// The rows changed: stay on the one that was picked, by its name.
    fn set_rows(&mut self, rows: Vec<Row>) {
        let was = self.at.map(|i| self.rows[i].text.clone());
        self.at = was.and_then(|t| rows.iter().position(|r| r.text == t && r.what.is_some()));
        self.rows = rows;
    }

    fn picked(&self) -> Option<&What> {
        self.rows.get(self.at?)?.what.as_ref()
    }

    /// The row under a pointer at `at`, if it does something.
    fn live_at(&self, at: Point<f64, Logical>) -> Option<usize> {
        self.block.row_at(at).filter(|i| self.rows[*i].what.is_some())
    }
}

impl Menu {
    /// `at` in the menu's own units.
    fn local(&self, at: Point<f64, Logical>) -> Point<f64, Logical> {
        let p = at - Wm::output_geometry(&self.output).loc.to_f64();
        (p.x / self.look.scale, p.y / self.look.scale).into()
    }

    /// A rectangle of the screen in the menu's own units, no part of it lost or gained.
    fn local_rect(&self, r: Rectangle<i32, Logical>) -> Rect {
        let from = self.local(r.loc.to_f64());
        let to = self.local((r.loc + r.size).to_f64());
        let (x, y) = (from.x.ceil() as i32, from.y.ceil() as i32);
        let (w, h) = (to.x.floor() as i32 - x, to.y.floor() as i32 - y);
        Rect::new((x, y).into(), (w.max(1), h.max(1)).into())
    }

    /// Put both boxes where they go.
    fn lay_out(&mut self) {
        let area = self.local_rect(self.area);
        let frame = self.local(self.frame.loc.to_f64()).to_i32_round();
        let from = match self.from {
            Anchor::Pointer(p) => Some(self.local(p).to_i32_round()),
            Anchor::Label => None,
        };
        let ruled: Vec<bool> = self.main.rows.iter().map(|r| r.ruled).collect();
        let shape = Shape {
            ruled: &ruled,
            width: WIDTH,
            // By pointer nobody needs the keys.
            foot: self.from == Anchor::Label,
        };
        let main = &mut self.main;
        main.first = shape.scroll(main.first, main.at, area.size.h);
        main.block = match from {
            Some(at) => shape.at_pointer(main.first, at, area),
            None => shape.at_label(main.first, frame, area),
        };
        let Some((sub, list)) = &mut self.beside else {
            return;
        };
        let opener = main.rows.iter().position(|r| r.what == Some(What::Open(*sub)));
        let Some(row) = opener.and_then(|i| main.block.rows[i]) else {
            self.beside = None;
            return;
        };
        let ruled: Vec<bool> = list.rows.iter().map(|r| r.ruled).collect();
        let shape = Shape {
            ruled: &ruled,
            width: SUB_WIDTH,
            foot: false,
        };
        list.first = shape.scroll(list.first, list.at, area.size.h);
        list.block = shape.beside(list.first, main.block.panel, row, area);
    }

    /// The box the keys act on: the one beside the menu once a row of it is picked.
    fn current(&mut self) -> &mut List {
        match &mut self.beside {
            Some((_, list)) if list.at.is_some() => list,
            _ => &mut self.main,
        }
    }

    fn in_beside(&self) -> bool {
        self.beside.as_ref().is_some_and(|(_, l)| l.at.is_some())
    }

    /// The pointer or a finger is at `at`: pick what is under it. True when something changed.
    fn hover(&mut self, at: Point<f64, Logical>) -> bool {
        let (from, to) = (self.local(self.pointer), self.local(at));
        self.pointer = at;
        if let Some((sub, list)) = &mut self.beside {
            if list.block.contains(to) {
                let hit = list.live_at(to);
                let opener = Some(What::Open(*sub));
                let back = self.main.rows.iter().position(|r| r.what == opener);
                let changed = hit.is_some() && hit != list.at || back != self.main.at;
                list.at = hit.or(list.at);
                self.main.at = back;
                return changed;
            }
            if list.block.aimed_at(from, to) {
                return false;
            }
        }
        let Some(hit) = self.main.live_at(to) else {
            return false;
        };
        let left = self.in_beside();
        if let Some((_, list)) = &mut self.beside {
            list.at = None;
        }
        let changed = self.main.at != Some(hit) || left;
        self.main.at = Some(hit);
        changed
    }
}

impl WindowMenu {
    /// It is out: the pointer reaches nothing below it.
    pub fn is_open(&self) -> bool {
        self.open.is_some()
    }

    /// Whether the menu wants a key pressed with `modifiers` ahead of the binds: one that moves
    /// in it, or a letter. Volume keys, Print and what is bound with a modifier stay binds.
    pub fn wants(&self, key: Keysym, modifiers: Modifiers) -> bool {
        self.is_open()
            && (modifiers - Modifiers::SHIFT).is_empty()
            && (matches!(
                key,
                Keysym::Up
                    | Keysym::Down
                    | Keysym::Left
                    | Keysym::Right
                    | Keysym::Home
                    | Keysym::End
                    | Keysym::Tab
                    | Keysym::ISO_Left_Tab
                    | Keysym::Return
                    | Keysym::KP_Enter
                    | Keysym::Escape
            ) || key.key_char().is_some_and(|c| !c.is_control()))
    }

    /// The rows of the menu and of the box beside it, as they read.
    #[cfg(test)]
    pub fn texts(&self) -> (Vec<String>, Vec<String>) {
        let texts = |l: &List| l.rows.iter().map(Row::describe).collect();
        let Some(m) = &self.open else {
            return Default::default();
        };
        let beside = m.beside.as_ref().map(|(_, l)| texts(l));
        (texts(&m.main), beside.unwrap_or_default())
    }

    /// The names of the picked rows, from the menu on.
    #[cfg(test)]
    pub fn picked(&self) -> Vec<String> {
        let name = |l: &List| l.at.map(|i| l.rows[i].text.clone());
        self.open.iter().fold(Vec::new(), |_, m| {
            let beside = m.beside.as_ref().and_then(|(_, l)| name(l));
            name(&m.main).into_iter().chain(beside).collect()
        })
    }

    /// The middle of the row called `text`, on the screen.
    #[cfg(test)]
    pub fn row(&self, text: &str) -> Point<f64, Logical> {
        let m = self.open.as_ref().expect("a menu is out");
        let find = |l: &List| {
            let i = l.rows.iter().position(|r| r.text == text)?;
            l.block.rows[i]
        };
        let beside = m.beside.as_ref().and_then(|(_, l)| find(l));
        let r = beside.or_else(|| find(&m.main)).expect("such a row, in view");
        let c = crate::wm::geometry::center(r).to_f64();
        let at = Point::from((c.x * m.look.scale, c.y * m.look.scale));
        at + Wm::output_geometry(&m.output).loc.to_f64()
    }

    /// The menu's box on the screen, and the one beside it.
    #[cfg(test)]
    pub fn boxes(&self) -> Vec<Rectangle<f64, Logical>> {
        let Some(m) = &self.open else { return Vec::new() };
        let origin = Wm::output_geometry(&m.output).loc.to_f64();
        let blocks = std::iter::once(&m.main).chain(m.beside.iter().map(|(_, l)| l));
        blocks
            .map(|l| {
                let p = l.block.panel.to_f64().upscale(m.look.scale);
                Rectangle::new(p.loc + origin, p.size)
            })
            .collect()
    }

    /// No menu, and nothing held for one.
    #[cfg(test)]
    pub fn idle(&self) -> bool {
        self.open.is_none() && self.touches.slots.is_empty() && !self.touches.pen
    }
}

impl State {
    /// Open `window`'s menu at `at` (global). Never called while the session is locked, nor for
    /// a right click that has a mouse bind.
    ///
    /// True when it opened: the click that asked for it then goes no further.
    pub(crate) fn open_window_menu(&mut self, window: &Window, at: Point<f64, Logical>) -> bool {
        self.show_window_menu_from(window, Anchor::Pointer(at))
    }

    /// `window_menu`: the menu of `window`, hanging from its label, or put it away.
    pub(crate) fn toggle_window_menu(&mut self, window: Option<Window>) {
        if self.hecate.window_menu.is_open() {
            self.close_window_menu();
        } else if let Some(window) = window {
            self.show_window_menu_from(&window, Anchor::Label);
        }
    }

    fn show_window_menu_from(&mut self, window: &Window, from: Anchor) -> bool {
        if !self.can_show_menu_for(window) {
            return false;
        }
        let output = match from {
            Anchor::Pointer(at) => self.hecate.wm.output_at(at),
            Anchor::Label => self.hecate.wm.output_for_window(window),
        };
        let Some(output) = output.cloned() else {
            return false;
        };
        let mut main = List::new(self.hecate.menu_rows(window));
        // By key the first row is picked; the pointer picks what it is on.
        if from == Anchor::Label {
            main.at = main.first_live();
        }
        let mut menu = Menu {
            window: window.clone(),
            from,
            look: look::read(),
            frame: self.menu_frame(window),
            area: Wm::usable_area(&output, &self.hecate.config),
            output,
            main,
            beside: None,
            pointer: self.hecate.pointer_location,
        };
        menu.lay_out();
        self.alt_tab_cancel();
        self.hecate.window_menu.touches.tap = None;
        self.hecate.window_menu.open = Some(menu);
        self.hecate.queue_redraw_all();
        true
    }

    /// Whether `window`'s menu may be out now.
    fn can_show_menu_for(&self, window: &Window) -> bool {
        let wm = &self.hecate.wm;
        let held = {
            let d = window.data();
            d.minimized || d.moving || d.resizing
        };
        window.alive()
            && !held
            && !wm.is_locked()
            && !wm.show_desktop
            && wm
                .workspace_of(window)
                .is_some_and(|ws| wm.is_workspace_active(ws.id))
            && !self.hecate.overview.open
            && !self.hecate.snap_layouts.picking
            && !self.keyboard_on_exclusive_layer()
    }

    fn menu_frame(&self, window: &Window) -> Rectangle<i32, Logical> {
        border::extents_for(&self.hecate.config, window).around(self.hecate.wm.window_rect(window))
    }

    /// Put the menu away and leave the window alone.
    pub(crate) fn close_window_menu(&mut self) {
        let m = &mut self.hecate.window_menu;
        m.touches.tap = None;
        if m.open.take().is_some() {
            self.hecate.queue_redraw_all();
        }
    }

    /// Once per loop iteration: close the menu for whatever takes its window, its screen or the
    /// keyboard away, keep its rows and its place right, and follow the pointer.
    pub(crate) fn refresh_window_menu(&mut self) {
        self.close_or_follow_menu();
        // The app under the pointer loses it to the menu, and has it back when that closes,
        // without waiting for the pointer to move.
        let open = self.hecate.window_menu.is_open();
        if self.hecate.window_menu.took_pointer != open {
            let pointer = self.hecate.seat.get_pointer().unwrap();
            // A button that is still down keeps it: look again when it is up.
            if !pointer.is_grabbed() && !self.hecate.wm.is_locked() {
                self.hecate.window_menu.took_pointer = open;
                self.warp_pointer(pointer.current_location());
            }
        }
    }

    fn close_or_follow_menu(&mut self) {
        let Some(m) = &self.hecate.window_menu.open else {
            return;
        };
        let here = self.hecate.wm.outputs().any(|o| *o == m.output);
        if !here || !self.can_show_menu_for(&m.window) || self.hecate.alt_tab.open {
            self.close_window_menu();
            return;
        }
        let rows = self.hecate.menu_rows(&m.window);
        let beside = m
            .beside
            .as_ref()
            .map(|(sub, _)| self.hecate.beside_rows(&m.window, *sub));
        let frame = self.menu_frame(&m.window);
        let area = Wm::usable_area(&m.output, &self.hecate.config);
        let pointer = self.hecate.pointer_location;
        let Some(m) = &mut self.hecate.window_menu.open else {
            return;
        };
        let mut stale = false;
        if m.main.rows != rows {
            m.main.set_rows(rows);
            stale = true;
        }
        if let (Some((_, list)), Some(rows)) = (&mut m.beside, beside)
            && list.rows != rows
        {
            list.set_rows(rows);
            stale = true;
        }
        // One that hangs from the pointer stays where it is.
        if (m.from == Anchor::Label && m.frame != frame) || m.area != area {
            m.frame = frame;
            m.area = area;
            stale = true;
        }
        if stale {
            m.lay_out();
            self.hecate.queue_redraw_all();
        }
        self.hover_menu(pointer);
    }

    /// Follow a pointer or a finger at `at`, if it moved: a row that opens something does.
    fn hover_menu(&mut self, at: Point<f64, Logical>) {
        let Some(m) = &mut self.hecate.window_menu.open else {
            return;
        };
        if m.pointer == at || !m.hover(at) {
            return;
        }
        if !m.in_beside() {
            self.open_beside(false);
        }
        self.hecate.queue_redraw_all();
    }

    /// Open what the picked row of the menu opens beside it, or close what another row opened.
    /// `pick`: by key, onto its first row.
    fn open_beside(&mut self, pick: bool) {
        let Some(m) = &self.hecate.window_menu.open else {
            return;
        };
        let sub = match m.main.picked() {
            Some(What::Open(sub)) => Some(*sub),
            _ => None,
        };
        let was = m.beside.as_ref().map(|(sub, _)| *sub);
        let rows = sub
            .filter(|_| was != sub)
            .map(|sub| self.hecate.beside_rows(&m.window, sub));
        let Some(m) = &mut self.hecate.window_menu.open else {
            return;
        };
        match (sub, rows) {
            (Some(sub), Some(rows)) => m.beside = Some((sub, List::new(rows))),
            (None, _) => m.beside = None,
            _ => {}
        }
        if let Some((_, list)) = m.beside.as_mut().filter(|_| pick) {
            list.at = list.first_live();
        }
        m.lay_out();
        self.hecate.queue_redraw_all();
    }

    /// Do what the picked row says.
    fn activate_menu_row(&mut self) {
        let Some(m) = &mut self.hecate.window_menu.open else {
            return;
        };
        let window = m.window.clone();
        match m.current().picked().cloned() {
            None => {}
            Some(What::Open(_)) => self.open_beside(true),
            Some(What::Do(action)) => {
                self.close_window_menu();
                self.do_action(action, Some(window));
            }
            Some(What::Workspace(id)) => {
                self.close_window_menu();
                self.hecate.wm.move_window_to_workspace(&window, id);
                self.focus_topmost();
                self.hecate.queue_redraw_all();
            }
        }
    }

    /// The session was locked: the menu is gone in the same frame, and nothing was done.
    pub(crate) fn window_menu_locked(&mut self) {
        let m = &mut self.hecate.window_menu;
        m.open = None;
        m.touches.tap = None;
    }

    /// A bind runs while the menu is out. It closes for one that acts on windows or takes their
    /// place; a volume key or a command leaves it.
    pub(crate) fn window_menu_before_bind(&mut self, bind: &BindValue) {
        let action = bind.action.as_ref().or(bind.on_press.as_ref());
        let stays = matches!(
            action,
            None | Some(Action::WindowMenu | Action::Spawn(_) | Action::SpawnSh(_) | Action::Signal(_))
        );
        if !stays && !bind.flags.allow_when_locked {
            self.close_window_menu();
        }
    }

    /// A key pressed while the menu is out; its release is swallowed. Never called while the
    /// session is locked or a dialog has the keyboard to itself.
    ///
    /// `key` is the symbol binds are matched with, whatever Caps Lock and the layout make of it.
    /// `digit`: the number on the key, also where the layout has that behind Shift.
    pub(crate) fn window_menu_key(&mut self, key: Keysym, digit: Option<usize>, modifiers: Modifiers) {
        let Some(m) = &mut self.hecate.window_menu.open else {
            return;
        };
        let in_beside = m.in_beside();
        let list = m.current();
        let back = modifiers.contains(Modifiers::SHIFT) || key == Keysym::ISO_Left_Tab;
        let to = match key {
            Keysym::Escape | Keysym::Left if in_beside => {
                m.beside = None;
                m.lay_out();
                return self.hecate.queue_redraw_all();
            }
            Keysym::Escape => return self.close_window_menu(),
            Keysym::Left => return,
            Keysym::Right if in_beside => return,
            Keysym::Right => return self.open_beside(true),
            Keysym::Return | Keysym::KP_Enter | Keysym::space => return self.activate_menu_row(),
            Keysym::Up => list.step(-1),
            Keysym::Down => list.step(1),
            Keysym::Tab | Keysym::ISO_Left_Tab => list.step(if back { -1 } else { 1 }),
            Keysym::Home => list.first_live(),
            Keysym::End => list.last_live(),
            _ => {
                let typed = key.key_char().filter(|c| c.is_alphabetic());
                let number = digit.and_then(|d| char::from_digit(d as u32, 10));
                let c = typed.map(|c| c.to_ascii_lowercase()).or(number);
                c.and_then(|c| list.jump(c))
            }
        };
        self.pick_menu_row(to);
    }

    /// Pick `row` of the box the keys act on.
    fn pick_menu_row(&mut self, row: Option<usize>) {
        let Some(m) = self.hecate.window_menu.open.as_mut().filter(|_| row.is_some()) else {
            return;
        };
        let in_beside = m.in_beside();
        m.current().at = row;
        if !in_beside {
            m.beside = None;
        }
        m.lay_out();
        self.hecate.queue_redraw_all();
    }

    /// The wheel turned while the menu is out: `down` to the next row.
    pub(crate) fn window_menu_wheel(&mut self, down: bool) {
        if let Some(m) = &mut self.hecate.window_menu.open {
            let to = m.current().step(if down { 1 } else { -1 });
            self.pick_menu_row(to);
        }
    }

    /// A button press while the menu is out. True when the menu took it.
    pub(crate) fn window_menu_button(&mut self, at: Point<f64, Logical>, button: u32, pressed: bool) -> bool {
        let took = pressed && self.window_menu_press(at, button);
        if took {
            // Its release goes to no client either.
            self.hecate.swallowed_buttons.push(button);
        }
        took
    }

    /// A press at `at`: a row does its thing, a press beside the menu puts it away. False when
    /// no menu is out.
    fn window_menu_press(&mut self, at: Point<f64, Logical>, button: u32) -> bool {
        let Some(on) = self.menu_hit(at) else {
            return false;
        };
        match on {
            Hit::Outside => self.close_window_menu(),
            Hit::Row if button == BTN_LEFT => self.click_menu(at),
            _ => {}
        }
        true
    }

    fn menu_hit(&self, at: Point<f64, Logical>) -> Option<Hit> {
        let m = self.hecate.window_menu.open.as_ref()?;
        let at = m.local(at);
        let boxes = m.beside.iter().map(|(_, l)| l).chain([&m.main]);
        let on = boxes.into_iter().find(|l| l.block.contains(at));
        Some(match on {
            None => Hit::Outside,
            Some(l) if l.live_at(at).is_some() => Hit::Row,
            Some(_) => Hit::Box,
        })
    }

    /// Do what the row at `at` says. One that opens a box does that without picking in it.
    fn click_menu(&mut self, at: Point<f64, Logical>) {
        let Some(m) = &mut self.hecate.window_menu.open else {
            return;
        };
        // On the row itself, whatever the pointer was heading for.
        m.pointer = at;
        m.hover(at);
        if matches!(m.current().picked(), Some(What::Open(_))) {
            self.open_beside(false);
        } else {
            self.activate_menu_row();
        }
    }

    /// A finger came down. True when the menu took it.
    pub(crate) fn window_menu_touch_down(&mut self, slot: TouchSlot, at: Point<f64, Logical>) -> bool {
        // A slot that was never seen lifted (its device went away) is a new finger now.
        let hit = self.menu_hit(at);
        let touches = &mut self.hecate.window_menu.touches;
        touches.slots.retain(|s| *s != slot);
        if touches.tap.as_ref().is_some_and(|t| t.slot == slot) {
            touches.tap = None;
        }
        let Some(hit) = hit else { return false };
        touches.slots.push(slot);
        if touches.tap.is_none() {
            let outside = matches!(hit, Hit::Outside);
            touches.tap = Some(Tap { slot, at, outside });
            self.hover_menu(at);
        }
        true
    }

    /// A finger moved. True when it is the menu's.
    pub(crate) fn window_menu_touch_motion(&mut self, slot: TouchSlot, at: Point<f64, Logical>) -> bool {
        let touches = &mut self.hecate.window_menu.touches;
        if !touches.slots.contains(&slot) {
            return false;
        }
        if let Some(tap) = touches.tap.as_mut().filter(|t| t.slot == slot) {
            tap.at = at;
            self.hover_menu(at);
        }
        true
    }

    /// A finger lifted. True when it was the menu's.
    pub(crate) fn window_menu_touch_up(&mut self, slot: TouchSlot) -> bool {
        let touches = &mut self.hecate.window_menu.touches;
        let Some(i) = touches.slots.iter().position(|s| *s == slot) else {
            return false;
        };
        touches.slots.swap_remove(i);
        if let Some(tap) = touches.tap.take_if(|t| t.slot == slot) {
            // Sliding off the menu, or onto it, does nothing.
            match self.menu_hit(tap.at) {
                Some(Hit::Outside) if tap.outside => self.close_window_menu(),
                Some(Hit::Row) if !tap.outside => self.click_menu(tap.at),
                _ => {}
            }
        }
        true
    }

    /// The touch sequence is void: nothing is picked.
    pub(crate) fn window_menu_touch_cancel(&mut self) {
        let touches = &mut self.hecate.window_menu.touches;
        touches.slots.clear();
        touches.tap = None;
    }

    /// The pen's tip went down or up at `at`. True when the menu took it.
    pub(crate) fn window_menu_pen(&mut self, at: Point<f64, Logical>, down: bool) -> bool {
        if !down {
            return std::mem::take(&mut self.hecate.window_menu.touches.pen);
        }
        let took = self.window_menu_press(at, BTN_LEFT);
        self.hecate.window_menu.touches.pen = took;
        took
    }
}

/// What a press landed on.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Hit {
    /// A row that does something.
    Row,
    /// Another part of the menu.
    Box,
    Outside,
}
