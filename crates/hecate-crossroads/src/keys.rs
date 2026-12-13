//! Shortcut triggers in their three spellings:
//!
//! - the portal's, from the XDG shortcuts spec: `CTRL+SHIFT+d`, `LOGO+F10` (modifiers `CTRL`,
//!   `ALT`, `SHIFT`, `NUM`, `LOGO`, then an xkb keysym name); some apps still send GTK's
//!   accelerator form, `<Control><Shift>d`, so that is read too;
//! - hecate's config syntax, which its `shortcuts register` takes: `Ctrl+Shift+d`, `Super+F10`;
//! - the words a dialog shows: `ctrl shift d`.

/// A portal trigger as hecate's config syntax. `None`: empty, or nothing hecate could bind.
pub fn from_portal(trigger: &str) -> Option<String> {
    let trigger = trigger.trim();
    if trigger.is_empty() {
        return None;
    }
    let mut mods: Vec<&'static str> = Vec::new();
    let key: &str = if trigger.starts_with('<') {
        // GTK accelerator: <Control><Shift>d
        let mut rest = trigger;
        while let Some(stripped) = rest.strip_prefix('<') {
            let end = stripped.find('>')?;
            push_mod(&mut mods, &stripped[..end])?;
            rest = &stripped[end + 1..];
        }
        rest
    } else {
        let parts: Vec<&str> = trigger.split('+').map(str::trim).collect();
        let (last, before) = parts.split_last()?;
        for m in before {
            push_mod(&mut mods, m)?;
        }
        last
    };
    if key.is_empty() || key.contains(char::is_whitespace) {
        return None;
    }
    let key = if key.len() == 1 && key.as_bytes()[0].is_ascii_alphabetic() {
        key.to_ascii_lowercase()
    } else {
        key.to_owned()
    };
    let mut out: Vec<&str> = ["Super", "Ctrl", "Alt", "Shift"]
        .into_iter()
        .filter(|m| mods.contains(m))
        .collect();
    out.push(&key);
    Some(out.join("+"))
}

fn push_mod(mods: &mut Vec<&'static str>, name: &str) -> Option<()> {
    let m = match name.to_ascii_uppercase().as_str() {
        "CTRL" | "CONTROL" | "PRIMARY" => "Ctrl",
        "ALT" | "MOD1" => "Alt",
        "SHIFT" => "Shift",
        "LOGO" | "SUPER" | "META" | "MOD4" => "Super",
        // Num Lock as a modifier: hecate ignores lock state, so it adds nothing
        "NUM" | "MOD2" => return Some(()),
        _ => return None,
    };
    if !mods.contains(&m) {
        mods.push(m);
    }
    Some(())
}

/// hecate's syntax back to the portal's, for `trigger_description` readers that parse it.
pub fn to_portal(key: &str) -> String {
    key.split('+')
        .map(|p| match p {
            "Ctrl" => "CTRL".to_owned(),
            "Alt" => "ALT".to_owned(),
            "Shift" => "SHIFT".to_owned(),
            "Super" | "Mod" => "LOGO".to_owned(),
            other => other.to_owned(),
        })
        .collect::<Vec<_>>()
        .join("+")
}

/// The words a dialog shows for a key in hecate's syntax: `ctrl shift d`, `mod F10`.
pub fn words(key: &str) -> String {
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

    #[test]
    fn portal_triggers() {
        assert_eq!(from_portal("CTRL+SHIFT+d").as_deref(), Some("Ctrl+Shift+d"));
        assert_eq!(from_portal("SHIFT+CTRL+D").as_deref(), Some("Ctrl+Shift+d"));
        assert_eq!(from_portal("LOGO+F10").as_deref(), Some("Super+F10"));
        assert_eq!(from_portal("CTRL+grave").as_deref(), Some("Ctrl+grave"));
        assert_eq!(from_portal("NUM+CTRL+a").as_deref(), Some("Ctrl+a"));
        assert_eq!(from_portal("XF86AudioPlay").as_deref(), Some("XF86AudioPlay"));
        assert_eq!(from_portal("<Control><Shift>m").as_deref(), Some("Ctrl+Shift+m"));
        assert_eq!(from_portal("<Primary>F5").as_deref(), Some("Ctrl+F5"));
        assert_eq!(from_portal(""), None);
        assert_eq!(from_portal("HYPER+a"), None);
        assert_eq!(from_portal("CTRL+"), None);
        assert_eq!(from_portal("<Control"), None);
    }

    #[test]
    fn spellings() {
        assert_eq!(to_portal("Ctrl+Shift+d"), "CTRL+SHIFT+d");
        assert_eq!(to_portal("Super+F10"), "LOGO+F10");
        assert_eq!(words("Ctrl+grave"), "ctrl `");
        assert_eq!(words("Super+F10"), "super F10");
    }
}
