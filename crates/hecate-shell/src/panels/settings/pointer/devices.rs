//! The pointing devices, tablets and touchscreens that are plugged in: their names, which are
//! the ones hecate's `[input."<name>"]` sections take, and what udev says they are.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Kind {
    Mouse,
    Touchpad,
    Touch,
    Tablet,
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct Device {
    pub name: String,
    pub kind: Kind,
    /// Something of this name types too. hecate switches devices off by name, keys and all.
    pub keyboard: bool,
    /// What you touch is what you see (`INPUT_PROP_DIRECT`): a screen, not a tablet on the desk.
    pub direct: bool,
}

/// `/`, or `$HECATE_SHELL_INPUT_ROOT` for tests and screenshots.
pub fn root() -> PathBuf {
    std::env::var_os("HECATE_SHELL_INPUT_ROOT")
        .filter(|r| !r.is_empty())
        .map_or_else(|| PathBuf::from("/"), PathBuf::from)
}

/// Every device under `root` (`sys/class/input` and udev's database), by name. A device with
/// several event nodes is listed once.
pub fn list(root: &Path) -> Vec<Device> {
    let Ok(entries) = std::fs::read_dir(root.join("sys/class/input")) else {
        return Vec::new();
    };
    // uinput devices: what programs make, not what is plugged in
    let virtual_input = root.join("sys/devices/virtual/input").canonicalize().ok();
    let mut keyboards = BTreeSet::new();
    let mut out: Vec<Device> = entries
        .filter_map(Result::ok)
        .filter(|e| e.file_name().to_string_lossy().starts_with("event"))
        .filter_map(|e| {
            let at = e.path();
            if let (Ok(real), Some(v)) = (at.canonicalize(), &virtual_input)
                && real.starts_with(v)
            {
                return None;
            }
            let read = |p: PathBuf| std::fs::read_to_string(p).ok();
            // sysfs ends the name with a newline; a space before it is part of the name
            let name = read(at.join("device/name"))?.trim_end_matches('\n').to_owned();
            let dev = read(at.join("dev"))?;
            let udev = read(root.join("run/udev/data").join(format!("c{}", dev.trim())))?;
            if has(&udev, "ID_INPUT_KEYBOARD=1") {
                keyboards.insert(name.clone());
            }
            Some(Device {
                kind: kind_of(&udev)?,
                direct: read(at.join("device/properties")).is_some_and(|p| is_direct(&p)),
                keyboard: false,
                name,
            })
        })
        .collect();
    out.sort();
    // a device with several nodes is one row, direct if any of them is
    out.dedup_by(|next, kept| {
        let same = next.name == kept.name && next.kind == kept.kind;
        kept.direct |= same && next.direct;
        same
    });
    for device in &mut out {
        device.keyboard = keyboards.contains(&device.name);
    }
    out
}

/// Bit 1 of sysfs's `device/properties`, hexadecimal words with the lowest last.
fn is_direct(properties: &str) -> bool {
    properties
        .split_whitespace()
        .last()
        .and_then(|w| u64::from_str_radix(w, 16).ok())
        .is_some_and(|bits| bits & 0b10 != 0)
}

fn has(udev: &str, key: &str) -> bool {
    udev.lines().any(|l| l.strip_prefix("E:") == Some(key))
}

fn kind_of(udev: &str) -> Option<Kind> {
    let has = |key: &str| has(udev, key);
    if has("ID_INPUT_TABLET_PAD=1") {
        None
    } else if has("ID_INPUT_TOUCHPAD=1") {
        Some(Kind::Touchpad)
    } else if has("ID_INPUT_TOUCHSCREEN=1") {
        Some(Kind::Touch)
    } else if has("ID_INPUT_TABLET=1") {
        Some(Kind::Tablet)
    } else if has("ID_INPUT_MOUSE=1") || has("ID_INPUT_POINTINGSTICK=1") || has("ID_INPUT_TRACKBALL=1") {
        Some(Kind::Mouse)
    } else {
        None
    }
}

#[cfg(test)]
pub fn fake_root(devices: &[(&str, &str)]) -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    for (i, (name, props)) in devices.iter().enumerate() {
        let event = dir.path().join(format!("sys/class/input/event{i}"));
        std::fs::create_dir_all(event.join("device")).unwrap();
        std::fs::write(event.join("device/name"), format!("{name}\n")).unwrap();
        std::fs::write(event.join("dev"), format!("13:{i}\n")).unwrap();
        let udev = dir.path().join("run/udev/data");
        std::fs::create_dir_all(&udev).unwrap();
        let text: String = props.split(' ').map(|p| format!("E:{p}=1\n")).collect();
        std::fs::write(udev.join(format!("c13:{i}")), text).unwrap();
    }
    dir
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn devices_are_sorted_into_kinds_and_listed_once() {
        let dir = fake_root(&[
            ("Logitech G Pro", "ID_INPUT ID_INPUT_MOUSE"),
            ("Logitech G Pro", "ID_INPUT ID_INPUT_MOUSE"),
            ("Keychron K2", "ID_INPUT ID_INPUT_KEYBOARD"),
            (
                "SynPS/2 Synaptics TouchPad",
                "ID_INPUT ID_INPUT_TOUCHPAD ID_INPUT_MOUSE",
            ),
            ("ELAN Touchscreen", "ID_INPUT ID_INPUT_TOUCHSCREEN"),
            ("Wacom Intuos Pen", "ID_INPUT ID_INPUT_TABLET"),
            ("Wacom Intuos Pad", "ID_INPUT ID_INPUT_TABLET ID_INPUT_TABLET_PAD"),
        ]);
        let got: Vec<(String, Kind)> = list(dir.path()).into_iter().map(|d| (d.name, d.kind)).collect();
        assert_eq!(
            got,
            [
                ("ELAN Touchscreen".to_owned(), Kind::Touch),
                ("Logitech G Pro".to_owned(), Kind::Mouse),
                ("SynPS/2 Synaptics TouchPad".to_owned(), Kind::Touchpad),
                ("Wacom Intuos Pen".to_owned(), Kind::Tablet),
            ]
        );
    }

    #[test]
    fn a_made_up_device_is_left_out() {
        let dir = fake_root(&[("Real", "ID_INPUT_MOUSE")]);
        let made = dir.path().join("sys/devices/virtual/input/input9/event9");
        std::fs::create_dir_all(made.join("device")).unwrap();
        std::fs::write(made.join("device/name"), "uinput mouse\n").unwrap();
        std::fs::write(made.join("dev"), "13:9\n").unwrap();
        std::fs::write(dir.path().join("run/udev/data/c13:9"), "E:ID_INPUT_MOUSE=1\n").unwrap();
        std::os::unix::fs::symlink(&made, dir.path().join("sys/class/input/event9")).unwrap();
        assert_eq!(list(dir.path()).len(), 1);
    }

    #[test]
    fn a_pointer_that_types_too_is_marked_whichever_node_does_the_typing() {
        let dir = fake_root(&[
            ("Logitech K400", "ID_INPUT_MOUSE ID_INPUT_KEYBOARD"),
            ("Receiver", "ID_INPUT_KEYBOARD"),
            ("Receiver", "ID_INPUT_MOUSE"),
            ("Plain", "ID_INPUT_MOUSE ID_INPUT_KEY"),
        ]);
        let got: Vec<(String, bool)> = list(dir.path())
            .into_iter()
            .map(|d| (d.name, d.keyboard))
            .collect();
        assert_eq!(
            got,
            [
                ("Logitech K400".to_owned(), true),
                ("Plain".to_owned(), false),
                ("Receiver".to_owned(), true),
            ]
        );
    }

    #[test]
    fn a_name_keeps_the_space_it_ends_in_and_a_screen_is_known() {
        let dir = fake_root(&[("Mouse ", "ID_INPUT_MOUSE"), ("Pen Display", "ID_INPUT_TABLET")]);
        let properties = dir.path().join("sys/class/input/event1/device/properties");
        std::fs::write(properties, "2\n").unwrap();
        let got = list(dir.path());
        assert_eq!(got[0].name, "Mouse ");
        assert!(!got[0].direct);
        assert!(got[1].direct);
        assert!(!is_direct("0\n") && !is_direct("1\n") && is_direct("1 3\n"));
    }
}
