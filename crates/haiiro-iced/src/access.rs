//! Larger text and stronger contrast, for every part of the kit and everything built on it.
//!
//! The two settings live in the shell's config file (`accessibility.textSize`: `normal`, `large`
//! or `larger`; `accessibility.strongerContrast`), which the shell's accessibility page writes.
//! [`crate::app`] reads it and follows it; a program that runs its own loop (the shell) feeds
//! [`set`] and multiplies what it asks the compositor for by [`scale`].
//!
//! **Larger text** draws the whole program 1.5 or 2 times as large ([`scale`], the program's
//! scale factor), so body text goes from 16 to 24 or 32 pixels and rows, fields and buttons grow
//! with it without any of them knowing. Two things do not follow that factor:
//!
//! - frames and hairlines keep their width: [`px`] gives a length that stays the same on screen,
//!   and [`crate::draw`] uses it for every line;
//! - small print grows less: a role under 16px comes out at 16 or 24 pixels on screen
//!   ([`crate::tokens::Role::size`]).
//!
//! **Stronger contrast** steps the muted and subtle inks up, makes hairlines and dashed rules
//! solid and clearer, turns the pine frame foam and makes dithered fills behind text flat.
//! It all comes from [`crate::Ink::color`] and [`crate::draw`], so nothing has to ask.

use std::path::{Path, PathBuf};

use iced::Subscription;
use iced::futures::channel::mpsc;
use iced::futures::{SinkExt, Stream, StreamExt};
use notify::{RecursiveMode, Watcher};

/// How large text is drawn.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum TextSize {
    /// Body text at 16 pixels.
    #[default]
    Normal,
    /// Body text at 24 pixels.
    Large,
    /// Body text at 32 pixels, the size the pad layouts use.
    Larger,
}

impl TextSize {
    /// The three, smallest first.
    pub const ALL: [TextSize; 3] = [TextSize::Normal, TextSize::Large, TextSize::Larger];

    /// The name in the config file.
    pub const fn name(self) -> &'static str {
        match self {
            TextSize::Normal => "normal",
            TextSize::Large => "large",
            TextSize::Larger => "larger",
        }
    }

    /// The size with this name; anything else is normal.
    pub fn from_name(name: &str) -> TextSize {
        TextSize::ALL
            .into_iter()
            .find(|s| s.name() == name)
            .unwrap_or_default()
    }

    /// The factor everything is drawn at.
    pub const fn scale(self) -> f32 {
        match self {
            TextSize::Normal => 1.,
            TextSize::Large => 1.5,
            TextSize::Larger => 2.,
        }
    }
}

/// The two settings.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct Access {
    pub text: TextSize,
    pub strong: bool,
}

impl Access {
    const fn pack(self) -> u8 {
        self.text as u8 | (self.strong as u8) << 2
    }

    const fn unpack(bits: u8) -> Access {
        Access {
            text: match bits & 3 {
                1 => TextSize::Large,
                2 => TextSize::Larger,
                _ => TextSize::Normal,
            },
            strong: bits & 4 != 0,
        }
    }

    /// What the shell's config says (`accessibility`). A key that is missing or wrong is its
    /// default, as the shell reads it.
    pub fn from_config(config: &serde_json::Value) -> Access {
        let section = &config["accessibility"];
        Access {
            text: TextSize::from_name(section["textSize"].as_str().unwrap_or_default()),
            strong: section["strongerContrast"].as_bool().unwrap_or(false),
        }
    }
}

#[cfg(not(test))]
mod store {
    use std::sync::atomic::{AtomicU8, Ordering};

    static CURRENT: AtomicU8 = AtomicU8::new(0);

    pub fn get() -> u8 {
        CURRENT.load(Ordering::Relaxed)
    }

    pub fn swap(bits: u8) -> u8 {
        CURRENT.swap(bits, Ordering::Relaxed)
    }
}

/// Tests run side by side in one process: each has settings of its own.
#[cfg(test)]
mod store {
    use std::cell::Cell;

    thread_local! {
        static CURRENT: Cell<u8> = const { Cell::new(0) };
    }

    pub fn get() -> u8 {
        CURRENT.get()
    }

    pub fn swap(bits: u8) -> u8 {
        CURRENT.replace(bits)
    }
}

/// The settings in force.
pub fn current() -> Access {
    Access::unpack(store::get())
}

/// Puts `access` in force. True when it differs from before: everything drawn is then stale.
pub fn set(access: Access) -> bool {
    store::swap(access.pack()) != access.pack()
}

/// The factor everything is drawn at.
pub fn scale() -> f32 {
    current().text.scale()
}

/// Whether stronger contrast is on.
pub fn strong() -> bool {
    current().strong
}

/// A length that is the same on screen at any text size: `px(1.)` is a hairline.
pub fn px(n: f32) -> f32 {
    n / scale()
}

/// A rectangle of iced's in the window's units, for what leaves iced as coordinates and keeps
/// its own: the runtime puts the text size on what it draws, not on the input method's caret.
pub fn in_window(r: iced::Rectangle) -> iced::Rectangle {
    r * scale()
}

/// `n` moved to the nearest screen pixel.
pub fn snap(n: f32) -> f32 {
    let scale = scale();
    (n * scale).round() / scale
}

/// The shell's config file, found as the shell finds it.
pub fn config_path() -> PathBuf {
    if let Some(p) = std::env::var_os("HECATE_SHELL_CONFIG").filter(|p| !p.is_empty()) {
        return PathBuf::from(p);
    }
    std::env::var_os("XDG_CONFIG_HOME")
        .filter(|p| !p.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            PathBuf::from(std::env::var_os("HOME").unwrap_or_else(|| "/".into())).join(".config")
        })
        .join("illogical-impulse")
        .join("config.json")
}

/// What the file at `path` says. No file is the defaults; one that cannot be read or is not
/// JSON (half written, say) is `None`: keep what was in force.
pub fn read(path: &Path) -> Option<Access> {
    match std::fs::read(path) {
        Ok(bytes) => serde_json::from_slice(&bytes)
            .ok()
            .map(|config| Access::from_config(&config)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Some(Access::default()),
        Err(_) => None,
    }
}

/// Puts what the config file says in force, for the start of a program.
pub fn load() {
    if let Some(access) = read(&config_path()) {
        set(access);
    }
}

/// The settings each time the config file changes them, and once at the start.
pub fn watch() -> Subscription<Access> {
    Subscription::run(changes)
}

fn changes() -> impl Stream<Item = Access> {
    iced::stream::channel(4, async move |out: mpsc::Sender<Access>| {
        follow(config_path(), out).await;
    })
}

/// Sends what `path` says now and after every change that alters it. The directory is watched,
/// so a file replaced by a rename is seen; while there is no directory yet, the nearest one
/// above it is, so nothing wakes up on a timer.
async fn follow(path: PathBuf, mut out: mpsc::Sender<Access>) {
    let (tx, mut events) = mpsc::unbounded::<()>();
    let watcher = notify::recommended_watcher(move |event: notify::Result<notify::Event>| {
        // Reading the file must not count as a change to it.
        if event.is_ok_and(|e| !e.kind.is_access()) {
            let _ = tx.unbounded_send(());
        }
    });
    let mut watcher = match watcher {
        Ok(watcher) => watcher,
        Err(e) => {
            log::warn!("haiiro-iced: can't watch {}: {e}", path.display());
            return;
        }
    };
    let mut watched: Option<PathBuf> = None;
    let mut last = None;
    loop {
        let nearest = path.ancestors().skip(1).find(|d| d.is_dir());
        if nearest != watched.as_deref() {
            if let Some(old) = watched.take() {
                let _ = watcher.unwatch(&old);
            }
            if let Some(dir) = nearest {
                match watcher.watch(dir, RecursiveMode::NonRecursive) {
                    Ok(()) => watched = Some(dir.to_path_buf()),
                    Err(e) => log::warn!("haiiro-iced: can't watch {}: {e}", dir.display()),
                }
            }
        }
        let now = read(&path);
        if now.is_some() && now != last {
            last = now;
            if let Some(now) = now
                && out.send(now).await.is_err()
            {
                return;
            }
        }
        if events.next().await.is_none() {
            return;
        }
        while events.try_recv().is_ok() {}
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;

    #[test]
    fn the_config_says_what_is_in_force() {
        let read = |json: &str| Access::from_config(&serde_json::from_str(json).unwrap());
        assert_eq!(read("{}"), Access::default());
        assert_eq!(
            read(r#"{"accessibility": {"textSize": "larger", "strongerContrast": true}}"#),
            Access {
                text: TextSize::Larger,
                strong: true
            }
        );
        // wrong values are the defaults, and one does not take the other with it
        assert_eq!(
            read(r#"{"accessibility": {"textSize": 24, "strongerContrast": true}}"#),
            Access {
                text: TextSize::Normal,
                strong: true
            }
        );
    }

    #[test]
    fn settings_survive_packing() {
        for text in TextSize::ALL {
            for strong in [false, true] {
                let access = Access { text, strong };
                assert_eq!(Access::unpack(access.pack()), access);
                assert_eq!(TextSize::from_name(text.name()), text);
            }
        }
    }

    #[test]
    fn a_hairline_keeps_its_width_on_screen() {
        for text in TextSize::ALL {
            set(Access { text, strong: false });
            assert_eq!(px(1.) * scale(), 1.);
            // and snapping lands on a screen pixel
            let at = snap(16. / 3.) * scale();
            assert!((at - at.round()).abs() < 0.001, "{at}");
        }
    }

    #[test]
    fn a_file_is_read_as_the_shell_reads_it() {
        let dir = std::env::temp_dir().join(format!("haiiro-access-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("config.json");
        assert_eq!(read(&file), Some(Access::default()), "no file");
        std::fs::write(&file, "{\"accessibility\":").unwrap();
        assert_eq!(read(&file), None, "half written");
        std::fs::write(&file, r#"{"accessibility": {"textSize": "large"}}"#).unwrap();
        assert_eq!(read(&file).map(|a| a.text), Some(TextSize::Large));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_change_is_followed_from_before_the_directory_exists() {
        let root = std::env::temp_dir().join(format!("haiiro-follow-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        let file = root.join("illogical-impulse").join("config.json");
        let (tx, mut rx) = mpsc::channel(16);
        let executor = <iced::executor::Default as iced::Executor>::new().unwrap();
        iced::Executor::spawn(&executor, follow(file.clone(), tx));
        let mut next = || {
            for _ in 0..1000 {
                if let Ok(access) = rx.try_recv() {
                    return access;
                }
                std::thread::sleep(Duration::from_millis(10));
            }
            panic!("no change seen");
        };
        assert_eq!(next(), Access::default());
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::thread::sleep(Duration::from_millis(300));
        // written as the shell writes it: a new file renamed over the old one
        for (json, text) in [("large", TextSize::Large), ("larger", TextSize::Larger)] {
            let new = file.with_extension("new");
            std::fs::write(&new, format!(r#"{{"accessibility": {{"textSize": "{json}"}}}}"#)).unwrap();
            std::fs::rename(&new, &file).unwrap();
            assert_eq!(next().text, text);
        }
        let _ = std::fs::remove_dir_all(&root);
    }
}
