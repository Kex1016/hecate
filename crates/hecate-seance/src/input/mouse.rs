//! The mouse, for a program that wants it.

use haiiro_iced::iced::keyboard::key::{Code, Named, Physical};
use haiiro_iced::iced::keyboard::{Key, Location, Modifiers};
use haiiro_iced::iced::mouse::Button;

use crate::vt::mode::Mode;
use crate::vt::mouse::{self, Encoder, EncoderSize, Position};
use crate::vt::{self, key};
use crate::widget::{Action, Core, KeyPress, Mouse, MouseAct};

/// Rows of the wheel that a program hears of as one turn: a notch.
const NOTCH: i32 = 3;
/// The most turns told for one move of the wheel, however fast.
const TURNS: i32 = 40;

/// Writes what the mouse does the way the program asked for.
#[derive(Default)]
pub struct Pointing {
    encoder: Option<Encoder<'static>>,
    /// Rows and columns of the wheel that make no whole notch yet.
    wheel: (i32, i32),
}

impl Pointing {
    /// The program has the mouse: tells it.
    pub fn tell(&mut self, core: &mut Core, mouse: Mouse) {
        if let Err(error) = self.write(core, mouse) {
            tracing::warn!("a click was lost: {error}");
        }
    }

    fn write(&mut self, core: &mut Core, mouse: Mouse) -> Result<(), vt::Error> {
        let mut say = Vec::new();
        match mouse.act {
            MouseAct::Down { button, .. } => say.push((mouse::Action::Press, named(button))),
            MouseAct::Up { button } => say.push((mouse::Action::Release, named(button))),
            MouseAct::Move => say.push((mouse::Action::Motion, mouse.held.and_then(named))),
            MouseAct::Left => return Ok(()),
            MouseAct::Wheel { rows, cols } => {
                self.wheel = (self.wheel.0 + rows, self.wheel.1 + cols);
                let (down, right) = (self.wheel.0 / NOTCH, self.wheel.1 / NOTCH);
                self.wheel = (self.wheel.0 % NOTCH, self.wheel.1 % NOTCH);
                let up_down = [mouse::Button::Four, mouse::Button::Five];
                let left_right = [mouse::Button::Six, mouse::Button::Seven];
                for (turns, buttons) in [(down, up_down), (right, left_right)] {
                    let button = buttons[usize::from(turns > 0)];
                    for _ in 0..turns.abs().min(TURNS) {
                        say.push((mouse::Action::Press, Some(button)));
                    }
                }
            }
        }
        let size = core.size();
        let (width, height) = size.cell();
        let encoder = match &mut self.encoder {
            Some(encoder) => encoder,
            none => none.insert(Encoder::new()?),
        };
        encoder
            .set_options_from_terminal(core.vt())
            .set_track_last_cell(true)
            .set_any_button_pressed(mouse.held.is_some())
            .set_size(EncoderSize {
                screen_width: u32::from(size.cols) * u32::from(width),
                screen_height: u32::from(size.rows) * u32::from(height),
                cell_width: width.into(),
                cell_height: height.into(),
                ..EncoderSize::default()
            })?;
        let mut out = Vec::new();
        for (action, button) in say {
            if button.is_none() && action != mouse::Action::Motion {
                continue;
            }
            let mut event = mouse::Event::new()?;
            event
                .set_action(action)
                .set_button(button)
                .set_mods(mods(mouse.mods))
                .set_position(Position {
                    x: mouse.spot.x,
                    y: mouse.spot.y,
                });
            encoder.encode_to_vec(&event, &mut out)?;
        }
        core.send(&out);
        Ok(())
    }

    /// The wheel in a full screen program that doesn't know the mouse: it gets arrow keys, unless it
    /// said that it doesn't want them.
    pub fn arrows(&mut self, core: &mut Core, rows: i32) {
        if !core.vt().mode(Mode::ALT_SCROLL).unwrap_or(false) {
            return;
        }
        let (named, code) = if rows < 0 {
            (Named::ArrowUp, Code::ArrowUp)
        } else {
            (Named::ArrowDown, Code::ArrowDown)
        };
        let press = KeyPress {
            action: Action::Press,
            key: Key::Named(named),
            modified: Key::Named(named),
            mods: Modifiers::empty(),
            physical: Physical::Code(code),
            location: Location::Standard,
            text: None,
        };
        for _ in 0..rows.abs().min(NOTCH * TURNS) {
            core.key(&press);
        }
    }
}

fn named(button: Button) -> Option<mouse::Button> {
    Some(match button {
        Button::Left => mouse::Button::Left,
        Button::Right => mouse::Button::Right,
        Button::Middle => mouse::Button::Middle,
        Button::Back => mouse::Button::Eight,
        Button::Forward => mouse::Button::Nine,
        Button::Other(_) => return None,
    })
}

fn mods(mods: Modifiers) -> key::Mods {
    let mut out = key::Mods::empty();
    out.set(key::Mods::SHIFT, mods.shift());
    out.set(key::Mods::CTRL, mods.control());
    out.set(key::Mods::ALT, mods.alt());
    out
}
