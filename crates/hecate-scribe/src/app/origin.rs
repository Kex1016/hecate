//! Where a file comes from on NixOS (plan part 10a, ScribeNix board): a file that resolves into
//! `/nix/store` opens read-only with a bar saying which option wrote it, when the links show it
//! (`/etc` entries from `environment.etc`, Home Manager's links), and `g s` looks for that
//! option in the CakeOS source.

use std::path::{Path, PathBuf};

/// Where CakeOS keeps its flake source on an installed machine.
pub const CAKEOS_SOURCE: &str = "/etc/cakeos";

/// Who wrote a store file, as far as the links tell.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Writer {
    /// A Home Manager link: the option that sets it (`xdg.configFile."kitty/kitty.conf"`, or the
    /// module's own option for a file it is known to write).
    HomeManager { option: String },
    /// A NixOS `/etc` entry (through `/etc/static`).
    NixOs { option: String },
}

impl Writer {
    pub fn option(&self) -> &str {
        match self {
            Writer::HomeManager { option } | Writer::NixOs { option } => option,
        }
    }

    pub fn who(&self) -> &'static str {
        match self {
            Writer::HomeManager { .. } => "Home Manager",
            Writer::NixOs { .. } => "NixOS",
        }
    }
}

/// A file that lives in the Nix store.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Store {
    /// Where the links end.
    pub target: PathBuf,
    /// Whether the opened path was itself a link (else it is a store path opened directly).
    pub linked: bool,
    pub writer: Option<Writer>,
}

impl Store {
    /// The store path shortened the way the status line shows it: `/nix/store/7hq2…-name`.
    pub fn short(&self) -> String {
        let s = self.target.to_string_lossy();
        match s.strip_prefix("/nix/store/") {
            Some(rest) if rest.len() > 33 && rest.is_char_boundary(4) && rest.is_char_boundary(32) => {
                format!("/nix/store/{}…{}", &rest[..4], &rest[32..])
            }
            _ => s.into_owned(),
        }
    }
}

/// Files whose writer is known by name: the option that sets them, not the raw link.
const KNOWN: &[(&str, &str)] = &[("hecate/config.toml", "wayland.windowManager.hecate.settings")];

/// Whether `path` resolves into the store, and who put it there. `home` and `config` are
/// `$HOME` and `$XDG_CONFIG_HOME`.
pub fn store(path: &Path, home: &Path, config: &Path) -> Option<Store> {
    let target = std::fs::canonicalize(path).ok()?;
    if !target.starts_with("/nix/store") {
        return None;
    }
    let mut hops = Vec::new();
    let mut p = path.to_path_buf();
    for _ in 0..40 {
        let Ok(t) = std::fs::read_link(&p) else { break };
        let next = if t.is_absolute() {
            t
        } else {
            p.parent().unwrap_or(Path::new("/")).join(t)
        };
        hops.push(next.clone());
        p = next;
    }
    let linked = !hops.is_empty();
    let shows = |needle: &str| hops.iter().any(|h| h.to_string_lossy().contains(needle));
    let writer = if shows("-home-manager-files/") || shows("-home-manager-generation/") {
        let option = if let Ok(rel) = path.strip_prefix(config) {
            let rel = rel.to_string_lossy();
            KNOWN
                .iter()
                .find(|(f, _)| *f == rel)
                .map(|(_, o)| o.to_string())
                .unwrap_or_else(|| format!("xdg.configFile.\"{rel}\""))
        } else if let Ok(rel) = path.strip_prefix(home) {
            format!("home.file.\"{}\"", rel.to_string_lossy())
        } else {
            "home.file".to_string()
        };
        Some(Writer::HomeManager { option })
    } else if hops.iter().any(|h| h.starts_with("/etc/static")) || shows("-etc/etc/") {
        path.strip_prefix("/etc").ok().map(|rel| Writer::NixOs {
            option: format!("environment.etc.\"{}\"", rel.to_string_lossy()),
        })
    } else {
        None
    };
    Some(Store {
        target,
        linked,
        writer,
    })
}

/// Where in the CakeOS source an option is set: the file and its 0-based line.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Found {
    pub file: PathBuf,
    pub line: usize,
}

const MAX_FILES: usize = 5000;
const MAX_FILE_BYTES: u64 = 1024 * 1024;

/// The strings to look for, most precise first: the whole option, then shorter tails of it
/// (`hecate.settings` matches `wayland.windowManager.hecate = { settings = ...`'s neighbour
/// spelling), and for `xdg.configFile."x"`-style options the quoted file name.
pub fn needles(option: &str) -> Vec<String> {
    let mut out = vec![option.to_string()];
    if let Some(q) = option.find('"') {
        out.push(option[q..].to_string());
        return out;
    }
    let parts: Vec<&str> = option.split('.').collect();
    for i in 1..parts.len().saturating_sub(1) {
        out.push(parts[i..].join("."));
    }
    out
}

/// Finds the first `.nix` file under `root` (git folders and links skipped, at most
/// [`MAX_FILES`] files of up to 1 MiB) that sets `option`. Blocking: run it off the UI thread.
pub fn find_option(root: &Path, option: &str) -> Option<Found> {
    let mut files = Vec::new();
    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        let Ok(rd) = std::fs::read_dir(&dir) else { continue };
        let mut entries: Vec<_> = rd.flatten().collect();
        entries.sort_by_key(|e| e.file_name());
        for e in entries {
            if files.len() >= MAX_FILES {
                break;
            }
            let Ok(ft) = e.file_type() else { continue };
            let name = e.file_name();
            if ft.is_dir() {
                if name != ".git" && name != "node_modules" && name != "target" {
                    stack.push(e.path());
                }
            } else if ft.is_file()
                && name.to_string_lossy().ends_with(".nix")
                && e.metadata().is_ok_and(|m| m.len() <= MAX_FILE_BYTES)
            {
                files.push(e.path());
            }
        }
    }
    files.sort();
    let texts: Vec<(PathBuf, String)> = files
        .into_iter()
        .filter_map(|f| std::fs::read_to_string(&f).ok().map(|t| (f, t)))
        .collect();
    for needle in needles(option) {
        for (f, t) in &texts {
            if let Some(line) = t
                .lines()
                .position(|l| l.contains(&needle) && !l.trim_start().starts_with('#'))
            {
                return Some(Found {
                    file: f.clone(),
                    line,
                });
            }
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::symlink;

    #[test]
    fn plain_files_are_not_store_files() {
        let d = tempfile::tempdir().unwrap();
        let f = d.path().join("a.toml");
        std::fs::write(&f, "").unwrap();
        assert_eq!(store(&f, d.path(), &d.path().join(".config")), None);
    }

    #[test]
    fn needles_go_from_whole_to_tail() {
        assert_eq!(
            needles("wayland.windowManager.hecate.settings"),
            vec![
                "wayland.windowManager.hecate.settings",
                "windowManager.hecate.settings",
                "hecate.settings"
            ]
        );
        assert_eq!(
            needles("xdg.configFile.\"kitty/kitty.conf\""),
            vec!["xdg.configFile.\"kitty/kitty.conf\"", "\"kitty/kitty.conf\""]
        );
    }

    #[test]
    fn finds_an_option_in_the_source() {
        let d = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(d.path().join("modules/desktops/hecate")).unwrap();
        std::fs::create_dir_all(d.path().join(".git")).unwrap();
        std::fs::write(d.path().join(".git/x.nix"), "hecate.settings = 1;").unwrap();
        std::fs::write(
            d.path().join("modules/desktops/hecate/home.nix"),
            "{\n  # hecate.settings is below\n  wayland.windowManager.hecate = {\n    enable = true;\n  };\n  wayland.windowManager.hecate.settings = { };\n}\n",
        )
        .unwrap();
        let f = find_option(d.path(), "wayland.windowManager.hecate.settings").unwrap();
        assert!(f.file.ends_with("home.nix"));
        assert_eq!(f.line, 5);
        assert_eq!(find_option(d.path(), "services.nothing.here"), None);
    }

    #[test]
    fn store_short_form() {
        let s = Store {
            target: "/nix/store/7hq2aaaaaaaaaaaaaaaaaaaaaaaaaaaa-hm_config.toml".into(),
            linked: true,
            writer: None,
        };
        assert_eq!(s.short(), "/nix/store/7hq2…-hm_config.toml");
    }

    #[test]
    fn links_through_the_store_name_their_writer() {
        // Only runs where a store exists (NixOS, the Nix sandbox): a link into any store path.
        let Some(any) = std::fs::read_dir("/nix/store")
            .ok()
            .and_then(|mut r| r.find_map(|e| e.ok().filter(|e| e.path().is_file()).map(|e| e.path())))
        else {
            return;
        };
        let d = tempfile::tempdir().unwrap();
        let home = d.path();
        let config = home.join(".config");
        let hm = home.join("x-home-manager-files/.config/hecate");
        std::fs::create_dir_all(&hm).unwrap();
        std::fs::create_dir_all(config.join("hecate")).unwrap();
        symlink(&any, hm.join("config.toml")).unwrap();
        symlink(hm.join("config.toml"), config.join("hecate/config.toml")).unwrap();
        let s = store(&config.join("hecate/config.toml"), home, &config).unwrap();
        assert!(s.linked);
        assert_eq!(
            s.writer,
            Some(Writer::HomeManager {
                option: "wayland.windowManager.hecate.settings".into()
            })
        );
        symlink(&any, config.join("other.conf")).unwrap();
        let s = store(&config.join("other.conf"), home, &config).unwrap();
        assert_eq!(
            s.writer, None,
            "a link straight into the store says nothing about who"
        );
    }
}
