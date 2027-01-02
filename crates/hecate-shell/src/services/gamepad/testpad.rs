//! Pads and games for tests, with nobody holding a pad (plan part 12): a uinput virtual 360
//! pad (`045e:028e`), a fake Steam virtual pad (`28de:11ff`), and a stand-in game that holds
//! a pad node open (with a Steam app id in its environment) while it runs any command, for
//! example a Wayland client that maps the game's window.
//!
//! The `hecate-testpad` binary drives these from a script; the VM test (G8) uses it. uinput
//! pads live under `/devices/virtual/`, so the shell under test needs `HECATE_TEST_PADS=1` to
//! count them as pads (Steam's virtual pad counts either way).

use std::ffi::CString;
use std::io;
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::time::Duration;

use evdev::uinput::VirtualDevice;
use evdev::{
    AbsInfo, AbsoluteAxisCode, AttributeSet, BusType, EventType, InputEvent, InputId, KeyCode, UinputAbsSetup,
};

use super::pads::{Axis, Button};

/// Which pad to make.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Model {
    /// A wired Xbox 360 pad, as `xpad` presents it.
    X360,
    /// Steam's virtual pad, as Steam makes it for Proton games and Big Picture.
    SteamVirtual,
    /// A HID pad with its right stick on `ABS_Z` and `ABS_RZ` (0 to 255, resting at 128) and no
    /// `ABS_RX`, as many pads in DirectInput mode report.
    DInput,
    /// The same pad just plugged in: no report yet, so the kernel says 0 on every axis.
    DInputFresh,
}

/// A uinput pad. Removed when dropped.
pub struct TestPad {
    dev: VirtualDevice,
    node: PathBuf,
    model: Model,
}

impl TestPad {
    pub fn new(model: Model) -> io::Result<TestPad> {
        let (name, vendor, product) = match model {
            Model::X360 => ("Microsoft X-Box 360 pad", 0x045e, 0x028e),
            Model::SteamVirtual => ("Microsoft X-Box 360 pad 0", 0x28de, 0x11ff),
            Model::DInput | Model::DInputFresh => ("USB gamepad", 0x0079, 0x0006),
        };
        let mut keys = AttributeSet::<KeyCode>::new();
        for k in [
            KeyCode::BTN_SOUTH,
            KeyCode::BTN_EAST,
            KeyCode::BTN_NORTH,
            KeyCode::BTN_WEST,
            KeyCode::BTN_TL,
            KeyCode::BTN_TR,
            KeyCode::BTN_SELECT,
            KeyCode::BTN_START,
            KeyCode::BTN_MODE,
            KeyCode::BTN_THUMBL,
            KeyCode::BTN_THUMBR,
        ] {
            keys.insert(k);
        }
        let mut b = VirtualDevice::builder()?
            .name(name)
            .input_id(InputId::new(BusType::BUS_USB, vendor, product, 0x0110))
            .with_keys(&keys)?;
        let stick = AbsInfo::new(0, -32768, 32767, 16, 128, 0);
        let trigger = AbsInfo::new(0, 0, 255, 0, 0, 0);
        let hat = AbsInfo::new(0, -1, 1, 0, 0, 0);
        let centred = AbsInfo::new(128, 0, 255, 0, 15, 0);
        let mut axes = vec![
            (AbsoluteAxisCode::ABS_X, stick),
            (AbsoluteAxisCode::ABS_Y, stick),
            (AbsoluteAxisCode::ABS_RX, stick),
            (AbsoluteAxisCode::ABS_RY, stick),
            (AbsoluteAxisCode::ABS_Z, trigger),
            (AbsoluteAxisCode::ABS_RZ, trigger),
            (AbsoluteAxisCode::ABS_HAT0X, hat),
            (AbsoluteAxisCode::ABS_HAT0Y, hat),
        ];
        if matches!(model, Model::DInput | Model::DInputFresh) {
            axes.retain(|(c, _)| *c != AbsoluteAxisCode::ABS_RX && *c != AbsoluteAxisCode::ABS_RY);
            for (c, info) in &mut axes {
                if *c == AbsoluteAxisCode::ABS_Z || *c == AbsoluteAxisCode::ABS_RZ {
                    *info = if model == Model::DInput { centred } else { trigger };
                }
            }
        }
        for (code, info) in axes {
            b = b.with_absolute_axis(&UinputAbsSetup::new(code, info))?;
        }
        let mut dev = b.build()?;
        // udev may take a moment to make the node.
        let mut node = None;
        for _ in 0..50 {
            if let Some(n) = dev
                .enumerate_dev_nodes_blocking()?
                .flatten()
                .find(|p| p.file_name().is_some_and(|n| n.as_bytes().starts_with(b"event")))
            {
                node = Some(n);
                break;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        let node = node.ok_or_else(|| io::Error::other("the uinput pad has no event node"))?;
        Ok(TestPad { dev, node, model })
    }

    /// `/dev/input/eventN`.
    pub fn node(&self) -> &Path {
        &self.node
    }

    pub fn press(&mut self, b: Button) -> io::Result<()> {
        self.button(b, true)
    }

    pub fn release(&mut self, b: Button) -> io::Result<()> {
        self.button(b, false)
    }

    fn button(&mut self, b: Button, down: bool) -> io::Result<()> {
        let v = down as i32;
        let key = |k: KeyCode| InputEvent::new(EventType::KEY.0, k.0, v);
        let abs = |a: AbsoluteAxisCode, v: i32| InputEvent::new(EventType::ABSOLUTE.0, a.0, v);
        let ev = match b {
            Button::A => key(KeyCode::BTN_SOUTH),
            Button::B => key(KeyCode::BTN_EAST),
            Button::X => key(KeyCode::BTN_WEST),
            Button::Y => key(KeyCode::BTN_NORTH),
            Button::LB => key(KeyCode::BTN_TL),
            Button::RB => key(KeyCode::BTN_TR),
            Button::View => key(KeyCode::BTN_SELECT),
            Button::Menu => key(KeyCode::BTN_START),
            Button::Guide => key(KeyCode::BTN_MODE),
            Button::LStick => key(KeyCode::BTN_THUMBL),
            Button::RStick => key(KeyCode::BTN_THUMBR),
            Button::LT => abs(AbsoluteAxisCode::ABS_Z, v * 255),
            Button::RT => abs(AbsoluteAxisCode::ABS_RZ, v * 255),
            Button::Up => abs(AbsoluteAxisCode::ABS_HAT0Y, -v),
            Button::Down => abs(AbsoluteAxisCode::ABS_HAT0Y, v),
            Button::Left => abs(AbsoluteAxisCode::ABS_HAT0X, -v),
            Button::Right => abs(AbsoluteAxisCode::ABS_HAT0X, v),
        };
        self.dev.emit(&[ev])
    }

    /// A `DInput` pad's first report: both axes of its resting right stick in one frame.
    #[cfg(test)]
    pub fn first_report(&mut self) -> io::Result<()> {
        let at_rest = |c: AbsoluteAxisCode| InputEvent::new(EventType::ABSOLUTE.0, c.0, 128);
        self.dev.emit(&[
            at_rest(AbsoluteAxisCode::ABS_Z),
            at_rest(AbsoluteAxisCode::ABS_RZ),
        ])
    }

    /// Sticks -1..1 (y down), triggers 0..1.
    pub fn axis(&mut self, a: Axis, value: f32) -> io::Result<()> {
        let stick = |v: f32| (v.clamp(-1.0, 1.0) * 32767.0) as i32;
        let byte = |v: f32| (128.0 + v.clamp(-1.0, 1.0) * 127.0) as i32;
        let (code, v) = match a {
            Axis::RightX if self.model == Model::DInput => (AbsoluteAxisCode::ABS_Z, byte(value)),
            Axis::RightY if self.model == Model::DInput => (AbsoluteAxisCode::ABS_RZ, byte(value)),
            Axis::LeftX => (AbsoluteAxisCode::ABS_X, stick(value)),
            Axis::LeftY => (AbsoluteAxisCode::ABS_Y, stick(value)),
            Axis::RightX => (AbsoluteAxisCode::ABS_RX, stick(value)),
            Axis::RightY => (AbsoluteAxisCode::ABS_RY, stick(value)),
            Axis::LT => (AbsoluteAxisCode::ABS_Z, (value.clamp(0.0, 1.0) * 255.0) as i32),
            Axis::RT => (AbsoluteAxisCode::ABS_RZ, (value.clamp(0.0, 1.0) * 255.0) as i32),
        };
        self.dev
            .emit(&[InputEvent::new(EventType::ABSOLUTE.0, code.0, v)])
    }
}

/// Parse a button name (`a`, `view`, `lb`, `up`, ...), case-insensitive.
pub fn parse_button(s: &str) -> Option<Button> {
    Some(match s.to_ascii_lowercase().as_str() {
        "a" | "south" => Button::A,
        "b" | "east" => Button::B,
        "x" | "west" => Button::X,
        "y" | "north" => Button::Y,
        "lb" => Button::LB,
        "rb" => Button::RB,
        "lt" => Button::LT,
        "rt" => Button::RT,
        "view" | "back" | "select" => Button::View,
        "menu" | "start" => Button::Menu,
        "guide" => Button::Guide,
        "ls" | "lstick" => Button::LStick,
        "rs" | "rstick" => Button::RStick,
        "up" => Button::Up,
        "down" => Button::Down,
        "left" => Button::Left,
        "right" => Button::Right,
        _ => return None,
    })
}

pub fn parse_axis(s: &str) -> Option<Axis> {
    Some(match s.to_ascii_lowercase().as_str() {
        "leftx" | "lx" => Axis::LeftX,
        "lefty" | "ly" => Axis::LeftY,
        "rightx" | "rx" => Axis::RightX,
        "righty" | "ry" => Axis::RightY,
        "lt" => Axis::LT,
        "rt" => Axis::RT,
        _ => return None,
    })
}

/// One script step.
#[derive(Debug, Clone, PartialEq)]
pub enum Step {
    Press(Button),
    Release(Button),
    /// Press, wait, release.
    Tap(Button, u64),
    Axis(Axis, f32),
    Sleep(u64),
}

/// Parse a script line: `press a`, `release a`, `tap a [ms]`, `axis lx 0.8`, `sleep 100`.
/// Blank lines and `#` comments give `None`.
pub fn parse_step(line: &str) -> Result<Option<Step>, String> {
    let line = line.split('#').next().unwrap_or("").trim();
    if line.is_empty() {
        return Ok(None);
    }
    let w: Vec<&str> = line.split_whitespace().collect();
    let button = |i: usize| {
        w.get(i)
            .and_then(|s| parse_button(s))
            .ok_or_else(|| format!("{line}: which button?"))
    };
    let num = |i: usize| w.get(i).and_then(|s| s.parse::<f64>().ok());
    Ok(Some(match w[0] {
        "press" => Step::Press(button(1)?),
        "release" => Step::Release(button(1)?),
        "tap" => Step::Tap(button(1)?, num(2).unwrap_or(60.0) as u64),
        "axis" => Step::Axis(
            w.get(1)
                .and_then(|s| parse_axis(s))
                .ok_or_else(|| format!("{line}: which axis?"))?,
            num(2).ok_or_else(|| format!("{line}: what value?"))? as f32,
        ),
        "sleep" => Step::Sleep(num(1).ok_or_else(|| format!("{line}: how long?"))? as u64),
        _ => return Err(format!("{line}: unknown step")),
    }))
}

impl TestPad {
    pub fn run(&mut self, step: &Step) -> io::Result<()> {
        match *step {
            Step::Press(b) => self.press(b),
            Step::Release(b) => self.release(b),
            Step::Tap(b, ms) => {
                self.press(b)?;
                std::thread::sleep(Duration::from_millis(ms));
                self.release(b)
            }
            Step::Axis(a, v) => self.axis(a, v),
            Step::Sleep(ms) => {
                std::thread::sleep(Duration::from_millis(ms));
                Ok(())
            }
        }
    }
}

/// The shell's own rumble on one pad: returns when it is over.
pub fn rumble(node: &Path, ms: u16) -> io::Result<()> {
    super::pads::rumble(node, ms)
}

/// The stand-in game: open `nodes` (kept open across exec), put `app_id` in the environment
/// as Steam does (`SteamAppId`), and become `command`. Returns only on failure.
pub fn hold_and_exec(nodes: &[PathBuf], app_id: Option<&str>, command: &[String]) -> io::Error {
    for node in nodes {
        let Ok(path) = CString::new(node.as_os_str().as_bytes()) else {
            return io::Error::other("bad path");
        };
        // No O_CLOEXEC: the command inherits the descriptor, so it is the holder.
        // SAFETY: a valid C string; the descriptor is deliberately leaked.
        let fd = unsafe { libc::open(path.as_ptr(), libc::O_RDONLY | libc::O_NONBLOCK) };
        if fd < 0 {
            return io::Error::last_os_error();
        }
    }
    let Some((prog, args)) = command.split_first() else {
        return io::Error::other("no command");
    };
    let mut cmd = std::process::Command::new(prog);
    cmd.args(args);
    if let Some(id) = app_id {
        cmd.env("SteamAppId", id);
    }
    std::os::unix::process::CommandExt::exec(&mut cmd)
}
