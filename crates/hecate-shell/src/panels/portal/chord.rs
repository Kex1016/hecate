//! A key pressed in the shortcuts dialog, written as hecate's config syntax (`Ctrl+Shift+d`,
//! `Super+F10`, `XF86AudioPlay`), which is what Crossroads registers. Also the words a dialog
//! shows for one (`ctrl shift d`).

use haiiro_iced::iced::keyboard::{Key, Modifiers, key::Named};

/// The xkb keysym name of a key, unshifted (`key` is iced's key without modifiers). `None`
/// for a modifier on its own or a key hecate couldn't name.
pub fn keysym(key: &Key) -> Option<String> {
    match key {
        Key::Character(c) => {
            let mut chars = c.chars();
            let ch = chars.next()?;
            if chars.next().is_some() {
                return None;
            }
            let name = match ch {
                'a'..='z' | '0'..='9' => ch.to_string(),
                'A'..='Z' => ch.to_ascii_lowercase().to_string(),
                '`' => "grave".into(),
                '-' => "minus".into(),
                '=' => "equal".into(),
                '[' => "bracketleft".into(),
                ']' => "bracketright".into(),
                '\\' => "backslash".into(),
                ';' => "semicolon".into(),
                '\'' => "apostrophe".into(),
                ',' => "comma".into(),
                '.' => "period".into(),
                '/' => "slash".into(),
                _ => return None,
            };
            Some(name)
        }
        Key::Named(n) => named(*n).map(str::to_owned),
        _ => None,
    }
}

fn named(n: Named) -> Option<&'static str> {
    use Named::*;
    Some(match n {
        F1 => "F1",
        F2 => "F2",
        F3 => "F3",
        F4 => "F4",
        F5 => "F5",
        F6 => "F6",
        F7 => "F7",
        F8 => "F8",
        F9 => "F9",
        F10 => "F10",
        F11 => "F11",
        F12 => "F12",
        F13 => "F13",
        F14 => "F14",
        F15 => "F15",
        F16 => "F16",
        F17 => "F17",
        F18 => "F18",
        F19 => "F19",
        F20 => "F20",
        F21 => "F21",
        F22 => "F22",
        F23 => "F23",
        F24 => "F24",
        Space => "space",
        Tab => "Tab",
        Enter => "Return",
        Backspace => "BackSpace",
        Delete => "Delete",
        Insert => "Insert",
        Home => "Home",
        End => "End",
        PageUp => "Prior",
        PageDown => "Next",
        ArrowLeft => "Left",
        ArrowRight => "Right",
        ArrowUp => "Up",
        ArrowDown => "Down",
        PrintScreen => "Print",
        Pause => "Pause",
        ScrollLock => "Scroll_Lock",
        AudioVolumeMute => "XF86AudioMute",
        AudioVolumeUp => "XF86AudioRaiseVolume",
        AudioVolumeDown => "XF86AudioLowerVolume",
        MicrophoneToggle => "XF86AudioMicMute",
        MediaPlayPause => "XF86AudioPlay",
        MediaPlay => "XF86AudioPlay",
        MediaPause => "XF86AudioPause",
        MediaStop => "XF86AudioStop",
        MediaTrackNext => "XF86AudioNext",
        MediaTrackPrevious => "XF86AudioPrev",
        MediaRecord => "XF86AudioRecord",
        LaunchApplication1 => "XF86Launch1",
        LaunchApplication2 => "XF86Launch2",
        Escape => "Escape",
        _ => return None,
    })
}

/// Keys that type nothing, so they may be a shortcut with no Ctrl, Alt or Super (hecate's own
/// rule, `input/shortcuts.rs`).
pub fn stands_alone(sym: &str) -> bool {
    (sym.starts_with('F') && sym[1..].parse::<u8>().is_ok())
        || sym.starts_with("XF86")
        || matches!(sym, "Pause" | "Scroll_Lock" | "Print")
}

/// A chord as hecate writes it, or why it can't be one.
pub fn chord(key: &Key, mods: Modifiers) -> Result<String, String> {
    let sym = keysym(key).ok_or_else(|| "that key can't be a shortcut".to_owned())?;
    let mut parts: Vec<&str> = Vec::new();
    if mods.logo() {
        parts.push("Super");
    }
    if mods.control() {
        parts.push("Ctrl");
    }
    if mods.alt() {
        parts.push("Alt");
    }
    if mods.shift() {
        parts.push("Shift");
    }
    if !(mods.logo() || mods.control() || mods.alt()) && !stands_alone(&sym) {
        return Err(format!(
            "{} alone would take a typing key from every app: add ctrl, alt or super",
            words(&sym)
        ));
    }
    parts.push(&sym);
    Ok(parts.join("+"))
}

/// The words a dialog shows for a key in hecate's syntax: `ctrl shift d`, `super F10`.
pub fn words(key: &str) -> String {
    if key.is_empty() {
        return "none".into();
    }
    key.split('+')
        .map(|p| match p {
            "Ctrl" | "Alt" | "Shift" | "Super" | "Mod" => p.to_ascii_lowercase(),
            "grave" => "`".into(),
            "minus" => "-".into(),
            "equal" => "=".into(),
            "comma" => ",".into(),
            "period" => ".".into(),
            "slash" => "/".into(),
            "backslash" => "\\".into(),
            "semicolon" => ";".into(),
            "apostrophe" => "'".into(),
            "bracketleft" => "[".into(),
            "bracketright" => "]".into(),
            other => other.to_owned(),
        })
        .collect::<Vec<_>>()
        .join(" ")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ch(s: &str) -> Key {
        Key::Character(s.into())
    }

    #[test]
    fn chords() {
        assert_eq!(
            chord(&ch("d"), Modifiers::CTRL | Modifiers::SHIFT).unwrap(),
            "Ctrl+Shift+d"
        );
        assert_eq!(chord(&ch("D"), Modifiers::CTRL).unwrap(), "Ctrl+d");
        assert_eq!(
            chord(&Key::Named(Named::F10), Modifiers::LOGO).unwrap(),
            "Super+F10"
        );
        assert_eq!(chord(&Key::Named(Named::F13), Modifiers::empty()).unwrap(), "F13");
        assert_eq!(chord(&ch("`"), Modifiers::CTRL).unwrap(), "Ctrl+grave");
        assert_eq!(
            chord(&Key::Named(Named::MediaPlayPause), Modifiers::empty()).unwrap(),
            "XF86AudioPlay"
        );
        assert!(
            chord(&ch("a"), Modifiers::SHIFT)
                .unwrap_err()
                .contains("typing key")
        );
        assert!(chord(&Key::Named(Named::Shift), Modifiers::SHIFT).is_err());
        assert!(chord(&ch("é"), Modifiers::CTRL).is_err());
    }

    #[test]
    fn spoken() {
        assert_eq!(words("Ctrl+grave"), "ctrl `");
        assert_eq!(words("Super+F10"), "super F10");
        assert_eq!(words(""), "none");
    }
}
