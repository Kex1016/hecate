//! The pointing devices, tablets and touchscreens that are plugged in: their names, which are
//! the ones hecate's `[input."<name>"]` sections take, and what udev says they are.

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
            let read = |p: PathBuf| std::fs::read_to_string(p).ok().map(|s| s.trim_end().to_owned());
            let name = read(at.join("device/name"))?;
            let dev = read(at.join("dev"))?;
            let udev = read(root.join("run/udev/data").join(format!("c{dev}")))?;
            Some(Device {
                name,
                kind: kind_of(&udev)?,
            })
        })
        .collect();
    out.sort();
    out.dedup();
    out
}

fn kind_of(udev: &str) -> Option<Kind> {
    let has = |key: &str| udev.lines().any(|l| l.strip_prefix("E:") == Some(key));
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
}
