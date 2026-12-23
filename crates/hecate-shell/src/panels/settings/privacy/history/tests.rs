use std::path::Path;

use super::*;

/// A `dconf` that keeps each key in a file of its directory.
const DCONF: &str = r#"
dir="$(dirname "$0")"
name="$(printf '%s' "$3$2" | tr '/' '_')"
case "$1" in
read) cat "$dir/_$(printf '%s' "$2" | tr '/' '_')" 2>/dev/null || true ;;
write) printf '%s\n' "$3" > "$dir/_$(printf '%s' "$2" | tr '/' '_')" ;;
*) exit 1 ;;
esac
"#;

fn places(dir: &Path) -> Places {
    let script = dir.join("dconf.sh");
    std::fs::write(&script, DCONF).unwrap();
    Places {
        xbel: dir.join("share/recently-used.xbel"),
        kdeglobals: dir.join("config/kdeglobals"),
        dconf: vec!["/bin/sh".into(), script.to_string_lossy().into_owned()],
    }
}

const XBEL: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<xbel version="1.0" xmlns:bookmark="http://www.freedesktop.org/standards/desktop-bookmarks">
  <bookmark href="file:///a" added="2026-12-01T10:00:00Z">
    <info><metadata owner="http://freedesktop.org"><bookmark:applications/></metadata></info>
  </bookmark>
  <bookmark
      href="file:///b" added="2026-12-01T10:00:00Z">
  </bookmark>
</xbel>
"#;

#[test]
fn unset_means_remembered_for_ever() {
    let dir = tempfile::tempdir().unwrap();
    let at = places(dir.path());
    assert_eq!(
        read(&at).unwrap(),
        Recent {
            remember: true,
            days: None,
            count: 0
        }
    );
}

#[test]
fn counts_the_files_in_the_list() {
    let dir = tempfile::tempdir().unwrap();
    let at = places(dir.path());
    std::fs::create_dir_all(at.xbel.parent().unwrap()).unwrap();
    std::fs::write(&at.xbel, XBEL).unwrap();
    assert_eq!(read(&at).unwrap().count, 2);
}

#[test]
fn clearing_leaves_an_empty_private_list() {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir().unwrap();
    let at = places(dir.path());
    std::fs::create_dir_all(at.xbel.parent().unwrap()).unwrap();
    std::fs::write(&at.xbel, XBEL).unwrap();
    clear(&at).unwrap();
    let left = std::fs::read_to_string(&at.xbel).unwrap();
    assert!(left.contains("<xbel") && left.contains("</xbel>") && !left.contains("file:///"));
    assert_eq!(read(&at).unwrap().count, 0);
    let mode = std::fs::metadata(&at.xbel).unwrap().permissions().mode();
    assert_eq!(mode & 0o777, 0o600);
}

#[test]
fn switching_off_tells_gtk_and_kde() {
    let dir = tempfile::tempdir().unwrap();
    let at = places(dir.path());
    std::fs::create_dir_all(at.kdeglobals.parent().unwrap()).unwrap();
    std::fs::write(
        &at.kdeglobals,
        "[General]\nName=haiiro\n\n[RecentDocuments]\nMaxEntries=5\nUseRecent=true\n\n[KDE]\nx=1\n",
    )
    .unwrap();
    set_remember(&at, false).unwrap();
    assert!(!read(&at).unwrap().remember);
    assert_eq!(
        std::fs::read_to_string(&at.kdeglobals).unwrap(),
        "[General]\nName=haiiro\n\n[RecentDocuments]\nMaxEntries=5\nUseRecent=false\n\n[KDE]\nx=1\n"
    );
    set_remember(&at, true).unwrap();
    assert!(read(&at).unwrap().remember);
}

#[test]
fn kde_gets_the_section_it_lacks() {
    let dir = tempfile::tempdir().unwrap();
    let at = places(dir.path());
    set_remember(&at, false).unwrap();
    let ini = std::fs::read_to_string(&at.kdeglobals).unwrap();
    assert!(ini.contains("[RecentDocuments]\nUseRecent=false\n"), "{ini}");
}

#[test]
fn a_kdeglobals_of_the_system_is_left_alone_and_said() {
    let dir = tempfile::tempdir().unwrap();
    let at = places(dir.path());
    std::fs::create_dir_all(at.kdeglobals.parent().unwrap()).unwrap();
    // a link into the store, as Home Manager makes them
    std::os::unix::fs::symlink("/nix/store/none-kdeglobals", &at.kdeglobals).unwrap();
    let said = set_remember(&at, false).unwrap_err();
    assert!(said.contains("Nix") && said.contains("KDE"), "{said}");
    assert!(std::fs::symlink_metadata(&at.kdeglobals).unwrap().is_symlink());
    assert!(!read(&at).unwrap().remember, "gtk was still told");
    // it remembers already, which is what "on" asks for
    set_remember(&at, true).unwrap();
}

#[test]
fn a_linked_kdeglobals_is_written_where_it_leads() {
    use std::os::unix::fs::{PermissionsExt, symlink};
    let dir = tempfile::tempdir().unwrap();
    let at = places(dir.path());
    let config = at.kdeglobals.parent().unwrap().to_owned();
    std::fs::create_dir_all(&config).unwrap();
    std::fs::create_dir_all(dir.path().join("dotfiles")).unwrap();
    let own = dir.path().join("dotfiles/kdeglobals");
    std::fs::write(&own, "[General]\nName=haiiro\n").unwrap();
    std::fs::set_permissions(&own, std::fs::Permissions::from_mode(0o644)).unwrap();
    symlink("hop", &at.kdeglobals).unwrap();
    symlink("../dotfiles/kdeglobals", config.join("hop")).unwrap();
    set_remember(&at, false).unwrap();
    assert!(std::fs::symlink_metadata(&at.kdeglobals).unwrap().is_symlink());
    assert!(std::fs::read_to_string(&own).unwrap().contains("UseRecent=false"));
    assert_eq!(
        std::fs::metadata(&own).unwrap().permissions().mode() & 0o777,
        0o644
    );
}

#[test]
fn a_link_that_ends_in_the_store_is_left_alone() {
    let dir = tempfile::tempdir().unwrap();
    let at = places(dir.path());
    let config = at.kdeglobals.parent().unwrap().to_owned();
    std::fs::create_dir_all(&config).unwrap();
    std::os::unix::fs::symlink("hop", &at.kdeglobals).unwrap();
    std::os::unix::fs::symlink("/nix/store/none-kdeglobals", config.join("hop")).unwrap();
    assert!(set_remember(&at, false).is_err());
    assert_eq!(
        std::fs::read_link(config.join("hop")).unwrap(),
        std::path::Path::new("/nix/store/none-kdeglobals")
    );
}

#[test]
fn the_age_is_kept() {
    let dir = tempfile::tempdir().unwrap();
    let at = places(dir.path());
    set_days(&at, Some(30)).unwrap();
    assert_eq!(read(&at).unwrap().days, Some(30));
    set_days(&at, None).unwrap();
    assert_eq!(read(&at).unwrap().days, None);
}

#[test]
fn a_dconf_that_fails_is_said() {
    let dir = tempfile::tempdir().unwrap();
    let mut at = places(dir.path());
    at.dconf = vec!["/bin/sh".into(), "-c".into(), "echo nope >&2; exit 3".into()];
    assert!(read(&at).unwrap_err().contains("nope"));
    assert!(set_remember(&at, false).unwrap_err().contains("nope"));
}

#[test]
fn steps_stop_at_the_ends() {
    assert_eq!(step(&DAYS, None, -1), None);
    assert_eq!(step(&DAYS, None, 1), Some(1));
    assert_eq!(step(&DAYS, Some(365), 1), Some(365));
    assert_eq!(step(&[1, 7, 30], 7, -1), 1);
    // a number of the config file's own steps to its neighbour
    assert_eq!(step(&[1, 7, 30], 10, 1), 30);
    assert_eq!(step(&[1, 7, 30], 10, -1), 7);
}
