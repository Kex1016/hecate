//! The option behind a dashed `nix` mark: a row only the Nix config can change names it, `y`
//! copies the name and Enter opens this machine's Nix file in Scribe.
//!
//! A row of the shared kind sets [`super::super::items::Setting::option`] and is done. A page
//! that draws itself draws [`Options::words`] and hands its keys to [`Options::key`].

use std::borrow::Cow;
use std::path::{Path, PathBuf};

use haiiro_iced::iced::keyboard::{Key, key::Named};

use super::super::region::facts::{self, Os};
#[cfg(not(test))]
use crate::panels::{common, launcher::apps};

/// What the two keys did, held by the settings window for the page that is up.
#[derive(Debug)]
pub struct Options {
    /// `/`, but for the tests.
    pub(in super::super) root: PathBuf,
    /// The key at hand is held down, not pressed again.
    pub(in super::super) held: bool,
    /// The option last acted on, and what came of it.
    said: Option<(String, &'static str)>,
    /// What would have been started.
    #[cfg(test)]
    pub(in super::super) did: Vec<Vec<String>>,
}

impl Default for Options {
    fn default() -> Options {
        Options {
            root: "/".into(),
            held: false,
            said: None,
            #[cfg(test)]
            did: Vec::new(),
        }
    }
}

impl Options {
    /// `y` and Enter on a row that names `option`. False: the key is not one of the two.
    pub fn key(&mut self, option: &str, key: &Key) -> bool {
        let said = match key.as_ref() {
            Key::Character("y") => {
                self.start(&["copy", option]);
                "copied"
            }
            // held, it would open a window for every repeat
            Key::Named(Named::Enter) if self.held => return true,
            Key::Named(Named::Enter) => match machine_file(&self.root) {
                Some(f) => {
                    self.start(&["hecate-scribe", &f.to_string_lossy()]);
                    return true;
                }
                None => "its file was not found",
            },
            _ => return false,
        };
        self.said = Some((option.to_owned(), said));
        true
    }

    #[cfg(test)]
    fn start(&mut self, what: &[&str]) {
        self.did.push(what.iter().map(|&w| w.to_owned()).collect());
    }

    #[cfg(not(test))]
    fn start(&mut self, what: &[&str]) {
        match what {
            ["copy", option] => common::copy_text(option),
            argv => apps::spawn(&argv.iter().map(|&w| w.to_owned()).collect::<Vec<_>>()),
        }
    }

    /// The option as the row shows it. Rows can share an option, so only the selected one says
    /// what a key just did.
    pub fn words(&self, option: &str, selected: bool) -> String {
        match &self.said {
            Some((o, said)) if selected && o == option => format!("{} · {said}", short(option)),
            _ => short(option).into_owned(),
        }
    }

    /// The cursor moved on.
    pub fn forget(&mut self) {
        self.said = None;
    }
}

/// A row's width in letters, about: a longer option would run into the value.
const FITS: usize = 50;

/// `option` without Home Manager's `home-manager.users.<name>.` where it is too long for a row.
fn short(option: &str) -> Cow<'_, str> {
    let own = option
        .strip_prefix("home-manager.users.")
        .filter(|_| option.len() > FITS)
        .and_then(|rest| match rest.strip_prefix('"') {
            Some(quoted) => quoted.split_once("\".").map(|(_, own)| own),
            None => rest.split_once('.').map(|(_, own)| own),
        });
    own.map_or(option.into(), |own| format!("…{own}").into())
}

/// This machine's own Nix file: the installer's on CakeOS, beside its hardware file, else the
/// one `nixos-generate-config` writes.
pub fn machine_file(root: &Path) -> Option<PathBuf> {
    let nix = |p: &PathBuf| p.extension().is_some_and(|e| e == "nix") && p.is_file();
    let installers = std::fs::read_dir(root.join("etc/cakeos/gen"))
        .into_iter()
        .flatten()
        .filter_map(|e| Some(e.ok()?.path()))
        .filter(|p| nix(p) && !p.to_string_lossy().ends_with("-hardware.nix"))
        .min();
    installers.or_else(|| Some(root.join("etc/nixos/configuration.nix")).filter(nix))
}

/// The option that sets what no page can change: the files hecate reads after `shell.toml`.
pub fn extra_files(root: &Path, user: &str) -> String {
    let option = "wayland.windowManager.hecate.extraConfigFiles";
    match facts::os(root) {
        // Home Manager's, in a file that is NixOS's
        Os::CakeOs => format!("home-manager.users.{}.{option}", nix_name(user)),
        Os::NixOs | Os::Other => option.to_owned(),
    }
}

/// A name as one part of a Nix path, quoted when Nix would not read it as a name.
pub fn nix_name(name: &str) -> Cow<'_, str> {
    let plain = name.starts_with(|c: char| c.is_ascii_alphabetic() || c == '_')
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || "_-'".contains(c));
    if plain {
        name.into()
    } else {
        format!("\"{name}\"").into()
    }
}

#[cfg(test)]
#[path = "option_tests.rs"]
mod tests;
