use super::*;

/// As flatpak 1.18 answers, cut short.
const LISTED: &str = r#"[
 {"application_id":"org.gtk.Gtk3theme.Breeze","name":"Breeze GTK theme","version":"6.5.2","branch":"3.22",
  "origin":"flathub","installation":"user","ref":"org.gtk.Gtk3theme.Breeze/x86_64/3.22",
  "options":"user,runtime","active_commit":"e3e6106ee312"},
 {"application_id":"org.example.Bottles","name":"Bottles","version":"51.21","branch":"stable",
  "origin":"flathub","installation":"system","ref":"org.example.Bottles/x86_64/stable",
  "options":"system","active_commit":"aaaaaaaaaaaa"}
]"#;

const WAITING: &str = r#"[
 {"application_id":"org.gtk.Gtk3theme.Breeze","name":"Breeze GTK theme","version":"6.8.4","branch":"3.22",
  "origin":"flathub","ref":"runtime/org.gtk.Gtk3theme.Breeze/x86_64/3.22","commit":"1e317026af47",
  "download_size":"192.5 kB"}
]"#;

#[test]
fn a_waiting_ref_is_matched_to_the_installed_one_of_its_installation() {
    let listed: Vec<Listed> = json_list(LISTED).unwrap();
    let apps = join(Inst::User, json_list(WAITING).unwrap(), &listed);
    let a = &apps[0];
    assert_eq!((a.from.as_str(), a.to.as_str()), ("6.5.2", "6.8.4"));
    assert!(a.runtime);
    assert_eq!(a.name, "org.gtk.Gtk3theme.Breeze 3.22");
    assert_eq!(a.size, 192_500);
    // the same ref isn't in the system installation
    assert!(join(Inst::System, json_list(WAITING).unwrap(), &listed).is_empty());
}

#[test]
fn a_rebuild_with_the_same_version_is_told_apart_by_its_commit() {
    let listed: Vec<Listed> = json_list(LISTED).unwrap();
    let waiting = r#"[{"application_id":"org.example.Bottles","name":"Bottles","version":"51.21",
      "branch":"stable","origin":"flathub","ref":"app/org.example.Bottles/x86_64/stable","commit":"bbbbbbbbbbbb"}]"#;
    let apps = join(Inst::System, json_list(waiting).unwrap(), &listed);
    assert_eq!((apps[0].from.as_str(), apps[0].to.as_str()), ("51.21", "bbbbbbb"));
    assert!(!apps[0].runtime);
}

#[test]
fn nothing_to_list_is_no_output() {
    assert!(json_list::<Waiting>("").unwrap().is_empty());
    assert!(json_list::<Waiting>("error: no").is_err());
    assert_eq!(parse_size("1.1\u{a0}GB"), 1_100_000_000);
    assert_eq!(parse_size("7\u{a0}bytes"), 7);
}

const OLD: &str = "[Application]\nname=org.example.Bottles\n[Context]\nshared=network;ipc;\n\
sockets=wayland;\nfilesystems=xdg-download:ro;!home;\n[Session Bus Policy]\norg.freedesktop.Notifications=talk\n";

#[test]
fn the_same_permissions_ask_nothing() {
    assert!(asks_more(&parse_perms(OLD), &parse_perms(OLD)).is_empty());
    let fewer = "[Context]\nshared=network;\n";
    assert!(asks_more(&parse_perms(OLD), &parse_perms(fewer)).is_empty());
}

#[test]
fn wider_access_is_asked_for_in_words() {
    let new = "[Context]\nshared=network;ipc;\nsockets=wayland;x11;\ndevices=all;\n\
filesystems=xdg-download;xdg-documents;\n[Session Bus Policy]\norg.freedesktop.Notifications=talk\n\
org.freedesktop.Flatpak=talk\n";
    let more = asks_more(&parse_perms(OLD), &parse_perms(new));
    let words: Vec<String> = more
        .iter()
        .map(|a| match &a.before {
            Some(b) => format!("{} (before: {b})", a.what),
            None => a.what.clone(),
        })
        .collect();
    assert_eq!(
        words,
        [
            "use every device, camera and microphone included",
            "use X11, where it can watch other X11 windows and keys",
            "read and change ~/documents",
            "read and change ~/downloads (before: read only)",
            "run any program on this computer, outside its sandbox",
        ]
    );
}

#[test]
fn an_app_with_no_folders_before_had_only_its_own() {
    let more = asks_more(
        &parse_perms("[Context]\nshared=network;\n"),
        &parse_perms("[Context]\nfilesystems=home;\n"),
    );
    assert_eq!(more[0].what, "read and change everything in your home folder");
    assert_eq!(more[0].before.as_deref(), Some("only its own folder"));
}

#[test]
fn a_folder_the_home_folder_already_covered_is_not_new() {
    let old = parse_perms("[Context]\nfilesystems=home;\n");
    assert!(
        asks_more(
            &old,
            &parse_perms("[Context]\nfilesystems=home;xdg-music;~/games:ro;\n")
        )
        .is_empty()
    );
    let host = asks_more(&old, &parse_perms("[Context]\nfilesystems=host;\n"));
    assert_eq!(
        host[0].what,
        "read and change everything in your files and the system's"
    );
}

#[test]
fn progress_is_read_from_an_update_line() {
    assert_eq!(progress("Updating… ████▌ 43%"), Some(0.43));
    assert_eq!(progress("Installing…"), None);
    assert_eq!(
        progress("Updating 2/4… ██ 50%  4.2\u{a0}MB/s  00:06"),
        Some(0.375)
    );
    assert_eq!(
        speed("Updating… 43%  4.2\u{a0}MB/s  00:06").as_deref(),
        Some("4.2 MB/s 00:06")
    );
    assert_eq!(speed("Installing…   0%  0 bytes/s"), None);
}

#[test]
fn a_full_disk_is_said_as_such() {
    let lines = vec!["error: While pulling: write: No space left on device".to_owned()];
    assert_eq!(failure(&lines), ("the disk is full".into(), true));
    let lines = vec!["Info: x".to_owned(), "error: Something else".to_owned()];
    assert_eq!(failure(&lines), ("Something else".into(), false));
}

#[test]
fn release_notes_and_the_verified_mark_come_from_the_component() {
    let catalogue = r#"<components>
 <component type="desktop">
  <id>org.other.App</id>
 </component>
 <component type="desktop">
  <id>org.example.Bottles.desktop</id>
  <releases>
   <release timestamp="1797638400" version="51.24">
    <description>
     <p>Runs &amp; installs
        faster.</p>
     <ul>
      <li>One</li>
      <li>Two</li>
     </ul>
    </description>
    <description xml:lang="de"><p>Nein</p></description>
   </release>
   <release timestamp="1" version="1"><description><p>Old</p></description></release>
  </releases>
  <custom><value key="flathub::verification::verified">true</value></custom>
 </component>
</components>"#;
    let found = find_component(catalogue.as_bytes(), "org.example.Bottles").unwrap();
    let notes = component_notes(&found);
    assert_eq!(notes.version, "51.24");
    assert_eq!(notes.released, Some(1797638400));
    assert!(notes.verified);
    assert_eq!(notes.lines, ["Runs & installs faster.", "One", "Two"]);
    assert!(find_component(catalogue.as_bytes(), "org.example.Missing").is_none());
}

#[test]
fn the_unused_question_is_read_and_pinned_runtimes_are_not() {
    let text = "These runtimes in installation 'user' are pinned and won't be removed; see flatpak-pin(1):\n  \
runtime/org.gtk.Gtk3theme.Breeze/x86_64/3.22\n\n\n 1.\t   \torg.freedesktop.Platform.ffmpeg-full\t24.08\tr\n \
2.\t   \torg.gtk.Gtk3theme.Adwaita-dark\t3.22\tr\n\nProceed with these changes to the user installation? [Y/n]: n\n";
    assert_eq!(
        parse_unused(text),
        [
            (
                "org.freedesktop.Platform.ffmpeg-full".to_owned(),
                "24.08".to_owned()
            ),
            ("org.gtk.Gtk3theme.Adwaita-dark".to_owned(), "3.22".to_owned()),
        ]
    );
}
