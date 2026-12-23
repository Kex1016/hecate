//! Larger text and stronger contrast: the shell's accessibility settings, which its config file
//! keeps. The kit follows them for every shell window (`haiiro_iced::access`); the compositor's own
//! panels (the window menu, Alt+Tab, the snap picker) read them each time they open, by the same
//! rules.

use std::path::Path;

/// How a panel is drawn.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Look {
    /// How much larger than normal everything but the lines is.
    pub scale: f64,
    pub strong: bool,
}

impl Default for Look {
    fn default() -> Self {
        Look {
            scale: 1.,
            strong: false,
        }
    }
}

impl Look {
    /// A length of the usual look in pixels of this one.
    pub fn px(self, length: i32) -> i32 {
        (length as f64 * self.scale).round() as i32
    }

    /// The usual length that fills `px` pixels of this look.
    pub fn units(self, px: i32) -> i32 {
        (px as f64 / self.scale).floor() as i32
    }
}

/// A config larger than this is not one.
const LIMIT: u64 = 4 << 20;

fn parse(text: &[u8]) -> Option<Look> {
    let config: serde_json::Value = serde_json::from_slice(text).ok()?;
    let section = &config["accessibility"];
    Some(Look {
        scale: match section["textSize"].as_str() {
            Some("large") => 1.5,
            Some("larger") => 2.,
            _ => 1.,
        },
        strong: section["strongerContrast"].as_bool().unwrap_or(false),
    })
}

/// What the file at `path` says. One that is missing, half written or not a plain file (a FIFO
/// would hang every screen) counts as none.
fn load(path: &Path) -> Look {
    let plain = std::fs::metadata(path).is_ok_and(|m| m.is_file() && m.len() <= LIMIT);
    let text = plain.then(|| std::fs::read(path).ok()).flatten();
    text.and_then(|t| parse(&t)).unwrap_or_default()
}

/// What the settings say now, from the shell's config file, found as the shell finds it.
#[cfg(not(test))]
pub fn read() -> Look {
    use std::path::PathBuf;
    let set = |name: &str| {
        std::env::var_os(name)
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
    };
    let path = set("HECATE_SHELL_CONFIG").or_else(|| {
        let config = set("XDG_CONFIG_HOME").or_else(|| Some(set("HOME")?.join(".config")))?;
        Some(config.join("illogical-impulse/config.json"))
    });
    path.map(|p| load(&p)).unwrap_or_default()
}

#[cfg(test)]
thread_local! {
    /// Tests don't read the settings of whoever runs them.
    pub static SET: std::cell::Cell<Look> = const { std::cell::Cell::new(Look { scale: 1., strong: false }) };
}

#[cfg(test)]
pub fn read() -> Look {
    SET.get()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn it_reads_what_the_shell_writes() {
        let dir = std::env::temp_dir().join(format!("hecate-look-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("config.json");
        let look = |text: &str| {
            std::fs::write(&file, text).unwrap();
            load(&file)
        };
        let set = |scale, strong| Look { scale, strong };
        let larger = r#"{"accessibility":{"textSize":"larger","strongerContrast":true}}"#;
        assert_eq!(look(larger), set(2., true));
        assert_eq!(look(r#"{"accessibility":{"textSize":"large"}}"#), set(1.5, false));
        // Missing or wrong: the shell's defaults.
        assert_eq!(look("{}"), set(1., false));
        assert_eq!(look(r#"{"accessibility":{"textSize":24}}"#), set(1., false));
        assert_eq!(look("{"), set(1., false));
        assert_eq!(load(&dir), set(1., false), "not a file");
        assert_eq!(load(&dir.join("none")), set(1., false));
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
