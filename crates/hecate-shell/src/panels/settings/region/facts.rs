//! What the system says about region and fonts. Read when the page comes up, off the UI thread.

use std::path::{Path, PathBuf};

/// Whose options the page names.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Os {
    CakeOs,
    NixOs,
    /// No Nix options here: the values show without a mark.
    #[default]
    Other,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Facts {
    pub os: Os,
    /// The login name.
    pub user: String,
    /// `Europe/Budapest`
    pub zone: String,
    /// The words apps use (`LANG`).
    pub language: String,
    /// Dates, numbers and paper (`LC_TIME`).
    pub formats: String,
    pub mono: String,
    pub sans: String,
    pub serif: String,
    /// This machine's own Nix file on CakeOS (`/etc/cakeos/gen/<name>.nix`).
    pub machine_file: Option<PathBuf>,
}

/// Everything but the fonts, from the file system under `root`.
pub fn read(root: &Path, env: impl Fn(&str) -> Option<String>) -> Facts {
    let text = |p: &str| std::fs::read_to_string(root.join(p)).unwrap_or_default();
    let nixos = shell_value(&text("etc/os-release"), "ID").as_deref() == Some("nixos");
    let gen_dir = root.join("etc/cakeos/gen");
    let conf = text("etc/locale.conf");
    let language = shell_value(&conf, "LC_ALL")
        .or_else(|| shell_value(&conf, "LANG"))
        .or_else(|| env("LANG").filter(|l| !l.is_empty()))
        .unwrap_or_else(|| "C".into());
    let formats = shell_value(&conf, "LC_ALL")
        .or_else(|| shell_value(&conf, "LC_TIME"))
        .or_else(|| env("LC_TIME").filter(|l| !l.is_empty()))
        .unwrap_or_else(|| language.clone());
    Facts {
        os: match (nixos, gen_dir.is_dir()) {
            (true, true) => Os::CakeOs,
            (true, false) => Os::NixOs,
            _ => Os::Other,
        },
        zone: std::fs::read_link(root.join("etc/localtime"))
            .ok()
            .and_then(|t| zone_of(&t))
            .unwrap_or_else(|| "UTC".into()),
        language,
        formats,
        machine_file: machine_file(&gen_dir),
        ..Facts::default()
    }
}

/// `KEY=value` or `KEY="value"` in a file of shell assignments; `None` when empty.
fn shell_value(text: &str, key: &str) -> Option<String> {
    text.lines()
        .find_map(|l| l.trim().strip_prefix(key)?.strip_prefix('='))
        .map(|v| v.trim().trim_matches(['"', '\'']).to_owned())
        .filter(|v| !v.is_empty())
}

/// The installer's file for this machine, beside its hardware file.
fn machine_file(dir: &Path) -> Option<PathBuf> {
    let mut all: Vec<PathBuf> = std::fs::read_dir(dir)
        .ok()?
        .filter_map(|e| Some(e.ok()?.path()))
        .filter(|p| p.extension().is_some_and(|e| e == "nix") && p.is_file())
        .filter(|p| !p.to_string_lossy().ends_with("-hardware.nix"))
        .collect();
    all.sort();
    all.into_iter().next()
}

/// The families fontconfig picks, into `f`.
pub fn fonts(f: &mut Facts) {
    let pick = |generic: &str| {
        std::process::Command::new("fc-match")
            .args(["-f", "%{family[0]}", generic])
            .stderr(std::process::Stdio::null())
            .output()
            .ok()
            .filter(|o| o.status.success())
            .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_owned())
            .unwrap_or_default()
    };
    f.mono = pick("monospace");
    f.sans = pick("sans-serif");
    f.serif = pick("serif");
}

/// The time zone a `localtime` link names.
pub fn zone_of(target: &Path) -> Option<String> {
    let t = target.to_str()?;
    let (_, zone) = t.rsplit_once("zoneinfo/")?;
    let zone = zone
        .strip_prefix("posix/")
        .or_else(|| zone.strip_prefix("right/"))
        .unwrap_or(zone);
    (!zone.is_empty()).then(|| zone.to_owned())
}

/// The city of a zone, for the settings list: `Europe/Budapest` is `budapest`.
pub fn city(zone: &str) -> String {
    zone.rsplit('/')
        .next()
        .unwrap_or_default()
        .replace('_', " ")
        .to_lowercase()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::symlink;

    fn root(files: &[(&str, &str)]) -> tempfile::TempDir {
        let d = tempfile::tempdir().unwrap();
        for (p, text) in files {
            let p = d.path().join(p);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(p, text).unwrap();
        }
        d
    }

    fn no_env(_: &str) -> Option<String> {
        None
    }

    #[test]
    fn a_zone_from_the_links_distributions_make() {
        let z = |s: &str| zone_of(Path::new(s));
        assert_eq!(
            z("/etc/zoneinfo/Europe/Budapest").as_deref(),
            Some("Europe/Budapest")
        );
        assert_eq!(
            z("../usr/share/zoneinfo/America/Argentina/Ushuaia").as_deref(),
            Some("America/Argentina/Ushuaia")
        );
        assert_eq!(z("/usr/share/zoneinfo/posix/UTC").as_deref(), Some("UTC"));
        assert_eq!(z("/etc/static/localtime"), None);
        assert_eq!(z("/usr/share/zoneinfo/"), None);
    }

    #[test]
    fn a_cakeos_machine() {
        let d = root(&[
            ("etc/os-release", "NAME=CakeOS\nID=nixos\n"),
            ("etc/locale.conf", "LANG=en_US.UTF-8\nLC_TIME=\"hu_HU.UTF-8\"\n"),
            ("etc/cakeos/gen/universe-hardware.nix", ""),
            ("etc/cakeos/gen/universe.nix", ""),
            ("etc/cakeos/gen/overrides/desktop.nix", ""),
        ]);
        symlink("/etc/zoneinfo/Europe/Budapest", d.path().join("etc/localtime")).unwrap();
        let f = read(d.path(), no_env);
        assert_eq!(f.os, Os::CakeOs);
        assert_eq!(f.zone, "Europe/Budapest");
        assert_eq!(
            (f.language.as_str(), f.formats.as_str()),
            ("en_US.UTF-8", "hu_HU.UTF-8")
        );
        assert_eq!(f.machine_file, Some(d.path().join("etc/cakeos/gen/universe.nix")));
    }

    #[test]
    fn plain_nixos_and_the_rest() {
        let d = root(&[
            ("etc/os-release", "ID=nixos\n"),
            ("etc/locale.conf", "LANG=de_DE.UTF-8\n"),
        ]);
        let f = read(d.path(), no_env);
        assert_eq!(
            (f.os, f.zone.as_str(), f.machine_file.clone()),
            (Os::NixOs, "UTC", None)
        );
        assert_eq!(
            f.formats, "de_DE.UTF-8",
            "without LC_TIME the formats follow the language"
        );

        let d = root(&[("etc/os-release", "ID=arch\n")]);
        assert_eq!(read(d.path(), no_env).os, Os::Other);
    }

    #[test]
    fn without_a_file_the_session_says_the_language() {
        let d = root(&[]);
        let f = read(d.path(), |k| (k == "LANG").then(|| "fi_FI.UTF-8".into()));
        assert_eq!(
            (f.language.as_str(), f.formats.as_str()),
            ("fi_FI.UTF-8", "fi_FI.UTF-8")
        );
        assert_eq!(read(d.path(), no_env).language, "C");
    }

    #[test]
    fn a_city_for_the_settings_list() {
        assert_eq!(city("Europe/Budapest"), "budapest");
        assert_eq!(city("America/New_York"), "new york");
        assert_eq!(city("UTC"), "utc");
    }
}
