//! Which device nodes are pads, read from sysfs.
//!
//! A pad node is an input device whose `KEY` capabilities have `BTN_GAMEPAD` (0x130) and whose
//! `ABS` capabilities have the left stick (`ABS_X`, `ABS_Y`). udev's joystick tag is not used:
//! on David's PC it also tags a 2.4G dongle's keyboard-style "System Control" node, which Wine
//! and Zen hold (G0). Nodes under `/devices/virtual/` count only when they are Steam's
//! (vendor `28de`), so OpenTabletDriver's virtual tablet and other uinput devices are skipped.
//!
//! Every pad has its `eventN` node, usually a `jsN` beside it, and sometimes a `hidrawN` on the
//! same HID device; a program can read the pad through any of them, so all are listed.

use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};

/// `BTN_GAMEPAD` (`BTN_SOUTH`).
pub const BTN_GAMEPAD: usize = 0x130;
const ABS_X: usize = 0;
const ABS_Y: usize = 1;
/// Valve's USB vendor id, on Steam's virtual pads.
pub const VALVE: u16 = 0x28de;
const BUS_BLUETOOTH: u16 = 0x05;
const BUS_VIRTUAL: u16 = 0x06;

/// One pad as sysfs describes it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PadNode {
    /// `/dev/input/eventN`.
    pub event: PathBuf,
    /// `/dev/input/jsN` and `/dev/hidrawN` of the same device, when there are any.
    pub others: Vec<PathBuf>,
    pub name: String,
    pub vendor: u16,
    pub product: u16,
    pub bustype: u16,
    /// Made by a program through uinput (only Steam's are kept).
    pub virtual_: bool,
    /// The kernel's device path (`/sys/devices/...`), for logs and for matching LEDs.
    pub syspath: PathBuf,
}

impl PadNode {
    /// Every node a program could hold to read this pad.
    pub fn all(&self) -> impl Iterator<Item = &Path> {
        std::iter::once(self.event.as_path()).chain(self.others.iter().map(PathBuf::as_path))
    }

    /// Steam's virtual pad (`28de:11ff`, "Microsoft X-Box 360 pad N").
    pub fn is_steam_virtual(&self) -> bool {
        self.virtual_ && self.vendor == VALVE
    }

    pub fn is_bluetooth(&self) -> bool {
        self.bustype == BUS_BLUETOOTH
    }
}

/// Where sysfs and /dev are; tests point these at a fixture tree.
#[derive(Debug, Clone)]
pub struct Roots {
    pub sys: PathBuf,
    pub dev: PathBuf,
    /// Count every uinput pad, not only Steam's: for the test pads of [`super::testpad`].
    /// On when `HECATE_TEST_PADS=1`.
    pub any_virtual: bool,
}

impl Default for Roots {
    fn default() -> Self {
        Roots {
            sys: PathBuf::from("/sys"),
            dev: PathBuf::from("/dev"),
            any_virtual: std::env::var_os("HECATE_TEST_PADS").is_some_and(|v| v == "1"),
        }
    }
}

/// Every pad node there is now, sorted by event node.
pub fn scan(roots: &Roots) -> Vec<PadNode> {
    let class = roots.sys.join("class/input");
    let Ok(entries) = fs::read_dir(&class) else {
        return Vec::new();
    };
    let mut names: Vec<String> = entries
        .flatten()
        .filter_map(|e| e.file_name().into_string().ok())
        .filter(|n| n.starts_with("event"))
        .collect();
    names.sort_by_key(|n| n[5..].parse::<u32>().unwrap_or(u32::MAX));
    names
        .into_iter()
        .filter_map(|n| pad_node(roots, &class, &n))
        .collect()
}

fn pad_node(roots: &Roots, class: &Path, event: &str) -> Option<PadNode> {
    // class/input/eventN -> devices/.../inputM/eventN; its `device` is inputM.
    let node = fs::canonicalize(class.join(event)).ok()?;
    let input = fs::canonicalize(node.join("device")).ok()?;
    let caps = input.join("capabilities");
    let key = read_bits(&caps.join("key"))?;
    let abs = read_bits(&caps.join("abs"))?;
    if !key.contains(&BTN_GAMEPAD) || !abs.contains(&ABS_X) || !abs.contains(&ABS_Y) {
        return None;
    }
    let id = input.join("id");
    let vendor = read_hex(&id.join("vendor")).unwrap_or(0);
    let product = read_hex(&id.join("product")).unwrap_or(0);
    let bustype = read_hex(&id.join("bustype")).unwrap_or(0);
    let virtual_ = input.components().any(|c| c.as_os_str() == "virtual") || bustype == BUS_VIRTUAL;
    if virtual_ && vendor != VALVE && !roots.any_virtual {
        return None;
    }
    let name = fs::read_to_string(input.join("name"))
        .map(|s| s.trim().to_owned())
        .unwrap_or_default();
    let mut others = Vec::new();
    // jsN sits beside eventN under inputM.
    if let Ok(entries) = fs::read_dir(&input) {
        let mut js: Vec<String> = entries
            .flatten()
            .filter_map(|e| e.file_name().into_string().ok())
            .filter(|n| n.starts_with("js"))
            .collect();
        js.sort();
        others.extend(js.into_iter().map(|n| roots.dev.join("input").join(n)));
    }
    // hidrawN sits on the HID device that inputM hangs off: walk up a few levels.
    let mut dir = input.parent();
    for _ in 0..3 {
        let Some(d) = dir else { break };
        if let Ok(entries) = fs::read_dir(d.join("hidraw")) {
            let mut raw: Vec<String> = entries
                .flatten()
                .filter_map(|e| e.file_name().into_string().ok())
                .filter(|n| n.starts_with("hidraw"))
                .collect();
            raw.sort();
            others.extend(raw.into_iter().map(|n| roots.dev.join(n)));
            break;
        }
        dir = d.parent();
    }
    Some(PadNode {
        event: roots.dev.join("input").join(event),
        others,
        name,
        vendor,
        product,
        bustype,
        virtual_,
        syspath: input,
    })
}

/// The bits set in a sysfs capability bitmap: space-separated hex words, most significant
/// first, each `usize::BITS` wide (64 on the machines this runs on).
pub fn parse_bits(text: &str) -> BTreeSet<usize> {
    let words: Vec<&str> = text.split_whitespace().collect();
    let mut bits = BTreeSet::new();
    for (i, word) in words.iter().rev().enumerate() {
        let Ok(v) = u64::from_str_radix(word, 16) else {
            continue;
        };
        for b in 0..64 {
            if v & (1 << b) != 0 {
                bits.insert(i * 64 + b);
            }
        }
    }
    bits
}

fn read_bits(path: &Path) -> Option<BTreeSet<usize>> {
    fs::read_to_string(path).ok().map(|t| parse_bits(&t))
}

fn read_hex(path: &Path) -> Option<u16> {
    let t = fs::read_to_string(path).ok()?;
    u16::from_str_radix(t.trim(), 16).ok()
}
