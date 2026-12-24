//! The keyboard layouts xkbcommon knows, from the rules list of xkeyboard-config
//! (`rules/evdev.lst`).

use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Layout {
    pub code: String,
    pub name: String,
    /// (variant, its name).
    pub variants: Vec<(String, String)>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Rules {
    pub layouts: Vec<Layout>,
}

/// The list: `$XKB_CONFIG_ROOT`, the one the package was built against, then the usual places.
pub fn find() -> Option<PathBuf> {
    let env = std::env::var_os("XKB_CONFIG_ROOT").map(PathBuf::from);
    let built = option_env!("HECATE_SHELL_XKB").map(PathBuf::from);
    env.into_iter()
        .chain(built)
        .chain(
            ["/run/current-system/sw/share/X11/xkb", "/usr/share/X11/xkb"]
                .into_iter()
                .map(PathBuf::from),
        )
        .map(|root| root.join("rules/evdev.lst"))
        .find(|p| p.is_file())
}

pub fn load(path: &Path) -> Rules {
    std::fs::read_to_string(path)
        .map(|t| parse(&t))
        .unwrap_or_default()
}

pub fn parse(text: &str) -> Rules {
    let mut rules = Rules::default();
    let mut section = "";
    for line in text.lines() {
        if let Some(name) = line.strip_prefix('!') {
            section = name.trim();
            continue;
        }
        let Some((key, rest)) = line.trim().split_once(char::is_whitespace) else {
            continue;
        };
        let rest = rest.trim();
        match section {
            "layout" if key != "custom" => rules.layouts.push(Layout {
                code: key.to_owned(),
                name: rest.to_owned(),
                variants: Vec::new(),
            }),
            "variant" => {
                // `dvorak   us: English (Dvorak)`
                if let Some((code, name)) = rest.split_once(':')
                    && let Some(l) = rules.layouts.iter_mut().find(|l| l.code == code.trim())
                {
                    l.variants.push((key.to_owned(), name.trim().to_owned()));
                }
            }
            _ => {}
        }
    }
    rules
}

impl Rules {
    pub fn layout(&self, code: &str) -> Option<&Layout> {
        self.layouts.iter().find(|l| l.code == code)
    }

    /// The (code, variant) of a layout by the name xkbcommon gives it.
    pub fn by_name(&self, name: &str) -> Option<(String, String)> {
        self.layouts.iter().find_map(|l| {
            if l.name == name {
                return Some((l.code.clone(), String::new()));
            }
            l.variants
                .iter()
                .find(|(_, n)| n == name)
                .map(|(v, _)| (l.code.clone(), v.clone()))
        })
    }

    /// What was typed: a code, a name, or the start of one name. `Err` says why there is none.
    pub fn find_typed(&self, typed: &str) -> Result<(String, String), String> {
        let want = typed.trim().to_lowercase();
        if want.is_empty() {
            return Err("Type a code or a name.".into());
        }
        if let Some(l) = self.layouts.iter().find(|l| l.code == want) {
            return Ok((l.code.clone(), String::new()));
        }
        if let Some(found) = self.layouts.iter().find(|l| l.name.to_lowercase() == want) {
            return Ok((found.code.clone(), String::new()));
        }
        let starts: Vec<&Layout> = self
            .layouts
            .iter()
            .filter(|l| l.name.to_lowercase().starts_with(&want))
            .collect();
        match starts.as_slice() {
            [one] => Ok((one.code.clone(), String::new())),
            [] => Err(format!("No layout is called {typed}.")),
            many => Err(format!(
                "Several match: {}.",
                many.iter()
                    .take(4)
                    .map(|l| format!("{} ({})", l.name, l.code))
                    .collect::<Vec<_>>()
                    .join(", ")
            )),
        }
    }
}
