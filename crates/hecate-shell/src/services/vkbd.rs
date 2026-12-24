//! Typing into other programs: a `zwp_virtual_keyboard_v1` client for the pad's on-screen
//! keyboard (the `osk` panel). Text in the shell's own fields goes through the kit; this is for
//! the windows of everything else.
//!
//! The keyboard gets a keymap of its own, in the way `wtype` does it: one keycode per character
//! the on-screen keyboard can type (printable ASCII, `€`, `£`) plus BackSpace, Return, the
//! arrows and a terminal's named keys, each on its own key with no modifier. Only ctrl and a letter
//! holds a modifier, around that letter's key. hecate (Smithay) hands that keymap to the
//! focused program with the keys, so the user's layout doesn't change what arrives.
//!
//! One thread does the Wayland side; [`send`] queues presses to it. It connects on the first
//! press and again after an error.

use std::fs::OpenOptions;
use std::io::Write;
use std::os::fd::AsFd;
use std::sync::OnceLock;
use std::sync::mpsc::{Receiver, Sender, channel};
use std::time::Instant;

use wayland_client::globals::{GlobalListContents, registry_queue_init};
use wayland_client::protocol::{wl_registry, wl_seat};
use wayland_client::{Connection, Dispatch, QueueHandle, delegate_noop};
use wayland_protocols_misc::zwp_virtual_keyboard_v1::client::{
    zwp_virtual_keyboard_manager_v1::ZwpVirtualKeyboardManagerV1 as Manager,
    zwp_virtual_keyboard_v1::ZwpVirtualKeyboardV1 as Keyboard,
};

/// One press for the focused program.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Press {
    Char(char),
    Backspace,
    Enter,
    Left,
    Right,
    Up,
    Down,
    Escape,
    Tab,
    Home,
    End,
    PageUp,
    PageDown,
    Insert,
    Delete,
    /// Ctrl held around this character's key.
    Control(char),
}

/// Ctrl in the protocol's modifier mask. It is one of the modifiers every XKB keymap has, in this
/// place.
const CONTROL: u32 = 1 << 2;

/// The keys with names of their own, first in the keymap.
const NAMED: [(Press, &str); 14] = [
    (Press::Backspace, "BackSpace"),
    (Press::Enter, "Return"),
    (Press::Left, "Left"),
    (Press::Right, "Right"),
    (Press::Up, "Up"),
    (Press::Down, "Down"),
    (Press::Escape, "Escape"),
    (Press::Tab, "Tab"),
    (Press::Home, "Home"),
    (Press::End, "End"),
    (Press::PageUp, "Prior"),
    (Press::PageDown, "Next"),
    (Press::Insert, "Insert"),
    (Press::Delete, "Delete"),
];

/// Every character the keymap has a key for.
pub fn chars() -> impl Iterator<Item = char> {
    (' '..='~').chain(['€', '£'])
}

/// The key of a press: its evdev code (the keymap's keycode less 8).
pub fn code(p: Press) -> Option<u32> {
    let i = match p {
        Press::Char(c) | Press::Control(c) => NAMED.len() + chars().position(|x| x == c)?,
        named => NAMED.iter().position(|(n, _)| *n == named)?,
    };
    Some(i as u32 + 1)
}

/// The keymap, as XKB text: keycode 9 is the first key.
pub fn keymap() -> String {
    let names: Vec<String> = NAMED
        .iter()
        .map(|(_, n)| (*n).to_owned())
        .chain(chars().map(|c| format!("U{:04X}", c as u32)))
        .collect();
    let mut codes = String::new();
    let mut symbols = String::new();
    for (i, name) in names.iter().enumerate() {
        codes.push_str(&format!("    <K{i}> = {};\n", i + 9));
        symbols.push_str(&format!("    key <K{i}> {{ [ {name} ] }};\n"));
    }
    format!(
        "xkb_keymap {{\nxkb_keycodes \"ley\" {{\n    minimum = 8;\n    maximum = {};\n{codes}}};\n\
         xkb_types \"ley\" {{ include \"complete\" }};\n\
         xkb_compatibility \"ley\" {{ include \"complete\" }};\n\
         xkb_symbols \"ley\" {{\n{symbols}}};\n}};\n",
        names.len() + 9
    )
}

/// What a key of the on-screen keyboard sends.
pub fn presses(text: &str) -> Vec<Press> {
    text.chars().map(Press::Char).collect()
}

/// Queue presses for the focused program.
pub fn send(presses: Vec<Press>) {
    if presses.is_empty() {
        return;
    }
    static TX: OnceLock<Sender<Vec<Press>>> = OnceLock::new();
    let tx = TX.get_or_init(|| {
        let (tx, rx) = channel();
        if let Err(e) = std::thread::Builder::new()
            .name("vkbd".into())
            .spawn(move || serve(rx))
        {
            tracing::warn!("vkbd: no thread: {e}");
        }
        tx
    });
    let _ = tx.send(presses);
}

struct Wl;

impl Dispatch<wl_registry::WlRegistry, GlobalListContents> for Wl {
    fn event(
        _: &mut Wl,
        _: &wl_registry::WlRegistry,
        _: wl_registry::Event,
        _: &GlobalListContents,
        _: &Connection,
        _: &QueueHandle<Wl>,
    ) {
    }
}

delegate_noop!(Wl: ignore wl_seat::WlSeat);
delegate_noop!(Wl: Manager);
delegate_noop!(Wl: Keyboard);

struct Link {
    conn: Connection,
    keyboard: Keyboard,
    start: Instant,
}

fn connect() -> Result<Link, String> {
    let conn = Connection::connect_to_env().map_err(|e| e.to_string())?;
    let (globals, mut queue) = registry_queue_init::<Wl>(&conn).map_err(|e| e.to_string())?;
    let qh = queue.handle();
    let seat: wl_seat::WlSeat = globals
        .bind(&qh, 1..=7, ())
        .map_err(|e| format!("wl_seat: {e}"))?;
    let manager: Manager = globals
        .bind(&qh, 1..=1, ())
        .map_err(|e| format!("zwp_virtual_keyboard_manager_v1: {e}"))?;
    let keyboard = manager.create_virtual_keyboard(&seat, &qh, ());
    // the keymap goes through a file: an unlinked one in the runtime dir
    let dir = std::env::var_os("XDG_RUNTIME_DIR").unwrap_or_else(|| std::env::temp_dir().into());
    let path = std::path::Path::new(&dir).join(format!("hecate-vkbd-{}", std::process::id()));
    let mut file = OpenOptions::new()
        .read(true)
        .write(true)
        .create_new(true)
        .open(&path)
        .map_err(|e| format!("keymap file: {e}"))?;
    let _ = std::fs::remove_file(&path);
    let mut text = keymap().into_bytes();
    text.push(0);
    file.write_all(&text).map_err(|e| format!("keymap file: {e}"))?;
    // XKB_KEYMAP_FORMAT_TEXT_V1
    keyboard.keymap(1, file.as_fd(), text.len() as u32);
    queue.roundtrip(&mut Wl).map_err(|e| e.to_string())?;
    Ok(Link {
        conn,
        keyboard,
        start: Instant::now(),
    })
}

fn serve(rx: Receiver<Vec<Press>>) {
    let mut link: Option<Link> = None;
    for presses in rx {
        if link.is_none() {
            match connect() {
                Ok(l) => link = Some(l),
                Err(e) => {
                    tracing::warn!("vkbd: {e}");
                    continue;
                }
            }
        }
        let Some(l) = &link else { continue };
        for p in presses {
            let Some(code) = code(p) else { continue };
            let t = l.start.elapsed().as_millis() as u32;
            let held = matches!(p, Press::Control(_));
            if held {
                l.keyboard.modifiers(CONTROL, 0, 0, 0);
            }
            l.keyboard.key(t, code, 1);
            l.keyboard.key(t + 1, code, 0);
            if held {
                l.keyboard.modifiers(0, 0, 0, 0);
            }
        }
        if let Err(e) = l.conn.flush() {
            tracing::warn!("vkbd: {e}");
            link = None;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_key_of_the_osk_has_a_code() {
        assert_eq!(code(Press::Backspace), Some(1));
        assert_eq!(code(Press::Down), Some(6));
        assert_eq!(code(Press::Char(' ')), Some(15));
        assert_eq!(code(Press::Char('a')), Some(15 + ('a' as u32 - ' ' as u32)));
        assert_eq!(code(Press::Control('c')), code(Press::Char('c')));
        assert!(code(Press::Char('€')).is_some() && code(Press::Char('£')).is_some());
        assert_eq!(code(Press::Char('ß')), None);
        // every key and every layer of the kit's keyboard
        use crate::panels::osk::presses;
        use haiiro_iced::pad::keyboard::{Half, KEYS, Keyboard, Layer, Tap};
        let mut k = Keyboard::for_terminal();
        k.open();
        for layer in Layer::TERMINAL {
            for half in [Half::Left, Half::Right] {
                for i in 0..KEYS {
                    k.tap(Tap::Layer(layer));
                    let Some(key) = k.tap(Tap::Key(half, i)) else {
                        continue;
                    };
                    let sent = presses(&key);
                    assert!(!sent.is_empty(), "{key:?} sends nothing");
                    for p in sent {
                        assert!(code(p).is_some(), "{key:?} has no key");
                    }
                }
            }
        }
    }

    #[test]
    fn the_keymap_names_one_symbol_per_key() {
        let k = keymap();
        assert!(k.contains("<K0> = 9;"));
        assert!(k.contains("key <K0> { [ BackSpace ] };"));
        assert!(k.contains("[ U0041 ]"), "A");
        assert!(k.contains("[ U20AC ]"), "€");
        let n = NAMED.len() + chars().count();
        assert!(k.contains(&format!("maximum = {};", n + 9)));
        assert_eq!(k.matches("key <K").count(), n);
    }
}

/// By hand, in a compositor with a window focused that shows keys (`wev`):
/// `cargo test -p hecate-shell --lib vkbd::live -- --ignored`.
#[cfg(test)]
mod live {
    use super::*;

    #[test]
    #[ignore]
    fn types_into_the_focused_window() {
        let mut p = presses("hi, Ley! €£");
        p.extend([Press::Left, Press::Backspace, Press::Enter]);
        // esc, tab … delete, each once, then ctrl and c with a plain c after it
        p.extend(NAMED[6..].iter().map(|(named, _)| *named));
        p.extend([Press::Control('c'), Press::Char('c')]);
        send(p);
        std::thread::sleep(std::time::Duration::from_secs(2));
    }
}
