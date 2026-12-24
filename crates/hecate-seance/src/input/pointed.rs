//! The mouse over the terminal, and the menu.

use haiiro_iced::iced::Task;

use super::*;

impl Hand {
    pub(super) fn pointed(&mut self, term: &Term, mouse: Mouse) -> Task<Message> {
        let Mouse { act, spot, mods, .. } = mouse;
        let frame = term.frame();
        self.spot = (act != MouseAct::Left).then_some(spot);
        self.ctrl = mods.control();
        if self.asks() {
            if let (Some(ask), MouseAct::Wheel { rows, .. }) = (self.asks.front_mut(), act) {
                ask.preview.scroll(rows as isize);
                ask.preview.seen();
            }
            return Task::none();
        }
        let program = frame.mouse && !mods.shift() && self.mode == Mode::Prompt;
        match act {
            MouseAct::Wheel { rows, cols } => {
                self.menu = None;
                let rows = if rows == 0 && mods.shift() { cols } else { rows };
                if program {
                    self.tell(term, move |r, core| r.pointing.tell(core, mouse));
                } else if self.mode == Mode::Prompt && frame.alternate {
                    if !mods.shift() {
                        self.tell(term, move |r, core| r.pointing.arrows(core, rows));
                    }
                } else if rows != 0 && self.mode != Mode::Links {
                    if self.mode == Mode::Prompt {
                        if rows > 0 || frame.scroll.top == 0 {
                            return Task::none();
                        }
                        self.mode = Mode::Scroll { wheel: true };
                    }
                    self.tell(term, move |r, core| r.wheel(core, rows));
                }
            }
            MouseAct::Down { button, count } => {
                if self.menu.take().is_some() {
                    self.drag = Some(Drag::Done);
                    return Task::none();
                }
                self.aim = self.hover.take().map(|l| l.target);
                if program {
                    self.drag = Some(Drag::Program);
                    self.tell(term, move |r, core| r.pointing.tell(core, mouse));
                    return Task::none();
                }
                self.drag = Some(Drag::Done);
                if self.mode == Mode::Links {
                    return self.click_link(term, spot);
                }
                match button {
                    Button::Left if mods.control() => self.drag = Some(Drag::Link(spot)),
                    Button::Left => {
                        self.drag = Some(Drag::Select { block: false, spot });
                        if self.mode == Mode::Select {
                            self.mode = Mode::Scroll { wheel: false };
                        }
                        self.tell(term, move |r, core| r.press(core, spot, count));
                    }
                    Button::Middle => return self.run(term, Command::Paste { selection: true }),
                    Button::Right => {
                        self.look_under(term, spot, Why::Menu);
                        self.menu = Some(Menu {
                            id: self.last,
                            spot,
                            on: 0,
                            waits: 2,
                            output: None,
                            link: None,
                        });
                        let id = self.last;
                        self.tell(term, move |r, core| r.printed_at(core, id, spot));
                    }
                    _ => {}
                }
            }
            MouseAct::Move => match self.drag {
                Some(Drag::Program) => self.tell(term, move |r, core| r.pointing.tell(core, mouse)),
                Some(Drag::Link(from)) => {
                    self.drag = Some(Drag::Select { block: true, spot });
                    self.tell(term, move |r, core| {
                        r.press(core, from, 1);
                        r.drag(core, spot, true);
                    });
                }
                Some(Drag::Select { block, .. }) => {
                    let spot = under_foot(spot, &frame, self.mode);
                    self.drag = Some(Drag::Select { block, spot });
                    self.tell(term, move |r, core| {
                        r.drag(core, Spot { beyond: 0, ..spot }, block)
                    });
                    if spot.beyond != 0 && self.pulls.is_none() {
                        let id = self.id();
                        self.pulls = Some(id);
                        return after(PULL, Own::Pull(id));
                    }
                }
                Some(Drag::Done) => {}
                None if program && frame.motion => {
                    self.tell(term, move |r, core| r.pointing.tell(core, mouse));
                }
                None => {
                    if self.ctrl {
                        self.hover(term);
                    } else {
                        self.hover = None;
                    }
                }
            },
            MouseAct::Up { .. } => match self.drag.take() {
                Some(Drag::Program) => self.tell(term, move |r, core| r.pointing.tell(core, mouse)),
                Some(Drag::Select { .. }) => self.tell(term, move |r, core| r.let_go(core, spot)),
                Some(Drag::Link(spot)) => self.look_under(term, spot, Why::Open),
                Some(Drag::Done) | None => {}
            },
            MouseAct::Left => self.hover = None,
        }
        Task::none()
    }

    /// The pointer is held past an edge: the view goes on without it moving.
    pub(super) fn pull(&mut self, term: &Term, id: u64) -> Task<Message> {
        if self.pulls != Some(id) {
            return Task::none();
        }
        match self.drag {
            Some(Drag::Select { block, spot }) if spot.beyond != 0 => {
                self.tell(term, move |r, core| r.drag(core, spot, block));
                after(PULL, Own::Pull(id))
            }
            _ => {
                self.pulls = None;
                Task::none()
            }
        }
    }

    pub(super) fn click_link(&mut self, term: &Term, spot: Spot) -> Task<Message> {
        let id = self.links.as_ref().map_or(0, |l| l.id);
        self.tell(term, move |r, core| r.label_at(core, id, spot));
        Task::none()
    }

    // --- the menu

    pub(super) fn menu_key(&mut self, term: &Term, key: &KeyPress, fresh: bool) -> Task<Message> {
        let seen = Self::seen(term).unwrap_or_default();
        let Some(menu) = &mut self.menu else {
            return Task::none();
        };
        let items = view::items(menu, &seen);
        let on = |from: usize, down: bool| {
            let mut at = from;
            for _ in 0..items.len() {
                at = (at + if down { 1 } else { items.len() - 1 }) % items.len();
                if items[at].on {
                    break;
                }
            }
            at
        };
        match &key.key {
            Key::Named(Named::Escape) => self.menu = None,
            Key::Named(Named::ArrowDown) => menu.on = on(menu.on, true),
            Key::Named(Named::ArrowUp) => menu.on = on(menu.on, false),
            Key::Named(Named::Enter) if fresh => {
                let (id, at) = (menu.id, menu.on);
                return self.choose(term, id, at);
            }
            _ => {
                let typed = key.text.as_deref().filter(|_| fresh && !key.mods.control());
                let at = typed.and_then(|t| items.iter().position(|i| i.on && i.key == t));
                if let Some(at) = at {
                    let id = menu.id;
                    return self.choose(term, id, at);
                }
            }
        }
        Task::none()
    }

    pub(super) fn choose(&mut self, term: &Term, id: u64, at: usize) -> Task<Message> {
        let seen = Self::seen(term).unwrap_or_default();
        let Some(menu) = self.menu.take_if(|m| m.id == id) else {
            return Task::none();
        };
        let mut items = view::items(&menu, &seen);
        if at >= items.len() || !items[at].on {
            return Task::none();
        }
        match items.swap_remove(at).does {
            view::Does::Run(command) => self.run(term, command),
            view::Does::CopyOutput(row) => {
                self.tell(term, move |r, core| r.copy_output_at(core, row));
                Task::none()
            }
            view::Does::Open(link) => self.open(link.target),
        }
    }
}

/// A place that the foot covers is past the edge, unless the grid went up for it.
fn under_foot(spot: Spot, frame: &widget::Frame, mode: Mode) -> Spot {
    let seen = frame.size.rows.saturating_sub(view::cover(mode, frame.size.zoom));
    if spot.beyond != 0 || spot.row < seen || frame.scroll.at_bottom() {
        return spot;
    }
    Spot {
        beyond: i32::from(spot.row - seen) + 1,
        ..spot
    }
}
