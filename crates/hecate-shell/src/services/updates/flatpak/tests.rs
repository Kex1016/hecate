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
            "run any program on this computer, outside its sandbox",
            "use every device, camera and microphone included",
            "use X11, where it can watch other X11 windows and keys",
            "read and change ~/documents",
            "read and change ~/downloads (before: read only)",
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

fn words(old: &str, new: &str) -> Vec<String> {
    asks_more(&parse_perms(old), &parse_perms(new))
        .into_iter()
        .map(|a| a.what)
        .collect()
}

const RUN_ANY: &str = "run any program on this computer, outside its sandbox";

/// GLib, which flatpak reads with, drops the space around `=`.
#[test]
fn spaces_around_the_equals_sign_hide_nothing() {
    for new in [
        "[Context]\nfilesystems =home;\n",
        "[Context]\nfilesystems= home;\n",
        " [Context]  \n  filesystems = home;\n",
    ] {
        assert_eq!(
            words("", new),
            ["read and change everything in your home folder"],
            "{new:?}"
        );
    }
    for new in [
        "[Session Bus Policy]\norg.freedesktop.Flatpak= talk\n",
        "[Session Bus Policy]\norg.freedesktop.Flatpak =talk\n",
        "[Session Bus Policy]\norg.freedesktop.*=talk\n",
    ] {
        assert_eq!(words("", new), [RUN_ANY], "{new:?}");
    }
}

/// A key given twice counts once, the last time: the installed version can't look as if it
/// had what it hadn't.
#[test]
fn a_key_given_twice_counts_the_last_time() {
    let old = "[Context]\nfilesystems=home;\nfilesystems=;\n";
    assert_eq!(
        words(old, "[Context]\nfilesystems=home;\n"),
        ["read and change everything in your home folder"]
    );
}

#[test]
fn what_is_not_understood_is_asked() {
    assert_eq!(
        words("", "[Session Bus Policy]\norg.example.Thing=shout\n"),
        ["something this shell doesn't know: org.example.Thing=shout"]
    );
    assert_eq!(
        words("", "[Context]\nteleport=yes;\n"),
        ["something this shell doesn't know: teleport=yes"]
    );
    assert_eq!(
        words("", "[Brand New Policy]\nx=1\n"),
        ["something this shell doesn't know: x=1"]
    );
    assert!(
        words(
            "",
            "[Application]\nname=a\n[Extension x]\ny=1\n[Environment]\nA=b\n"
        )
        .is_empty()
    );
}

/// `home` and `host` don't reach everything under their names.
#[test]
fn what_home_and_host_leave_out_is_asked() {
    let home = "[Context]\nfilesystems=home;\n";
    for more in [
        "~/.var/app",
        "~/.var",
        "xdg-data/flatpak",
        "~/.local/share/flatpak",
        "home/.var/app",
    ] {
        assert_eq!(
            words(home, &format!("[Context]\nfilesystems=home;{more};\n")).len(),
            1,
            "{more}"
        );
    }
    let host = "[Context]\nfilesystems=host;\n";
    for more in [
        "/tmp",
        "/run/docker.sock",
        "/var/lib",
        "/root",
        "/etc",
        "/usr/bin",
        "host-etc",
        "host-root",
        "xdg-run/x",
    ] {
        assert_eq!(
            words(host, &format!("[Context]\nfilesystems=host;{more};\n")).len(),
            1,
            "{more}"
        );
    }
    for more in [
        "home",
        "~/games",
        "xdg-music",
        "/mnt/disk",
        "/media/x",
        "/run/media/me",
    ] {
        assert!(
            words(host, &format!("[Context]\nfilesystems=host;{more};\n")).is_empty(),
            "{more}"
        );
    }
    for more in ["~/games", "xdg-config/x"] {
        assert!(
            words(home, &format!("[Context]\nfilesystems=home;{more};\n")).is_empty(),
            "{more}"
        );
    }
}

#[test]
fn a_refusal_that_goes_away_is_asked() {
    let old = "[Context]\nfilesystems=home;!~/.ssh;\n";
    assert_eq!(
        words(old, "[Context]\nfilesystems=home;\n"),
        ["read and change ~/.ssh, which it was kept out of"]
    );
    assert_eq!(
        words(old, "[Context]\nfilesystems=home;~/.ssh;\n"),
        ["read and change ~/.ssh"]
    );
    // nothing reaches it any more
    assert!(words(old, "[Context]\nfilesystems=xdg-music;\n").is_empty());
    assert!(words(old, "[Context]\n").is_empty());
}

#[test]
fn the_gravest_come_first() {
    let new = "[Context]\nshared=network;\nsockets=x11;wayland;pulseaudio;cups;ssh-auth;\ndevices=dri;all;\n\
features=bluetooth;\nfilesystems=host;xdg-music;\n[Session Bus Policy]\norg.a.B=talk\norg.freedesktop.Flatpak=talk\n";
    let said = words("", new);
    assert_eq!(said.len(), 13);
    assert_eq!(said[0], RUN_ANY);
    assert_eq!(
        said[1],
        "read and change everything in your files and the system's"
    );
    let at = |w: &str| said.iter().position(|s| s.contains(w)).unwrap();
    for grave in ["SSH", "X11", "every device"] {
        assert!(at(grave) < at("the network"), "{grave}");
    }
}

/// Characters that turn the text around or take no room are never drawn, and nothing is long.
#[test]
fn what_an_app_says_is_drawn_plain() {
    let long = format!(
        "[Session Bus Policy]\norg.free\u{202e}desktop.{}=talk\n",
        "x".repeat(5000)
    );
    let said = words("", &long);
    assert!(!said[0].contains('\u{202e}'), "{}", said[0]);
    assert!(said[0].chars().count() <= 200);
    // two long names that only differ past the cut are still two requests
    let named = |end: &str| {
        let text = format!(
            "[Session Bus Policy]\n{}{end}{}=talk\n",
            "n".repeat(300),
            "n".repeat(300)
        );
        asks_more(&parse_perms(""), &parse_perms(&text))
    };
    assert_ne!(named("a"), named("b"));
}

fn listed(reference: &str, options: &str) -> Listed {
    let mut parts = reference.split('/');
    Listed {
        name: "Old".into(),
        application_id: parts.next().unwrap_or_default().into(),
        version: "1".into(),
        branch: "1".into(),
        origin: "t".into(),
        installation: "user".into(),
        reference: reference.into(),
        options: options.into(),
        active_commit: "8cecfd031a93".into(),
    }
}

const REPLACED: &str = r#"[
{"origin":"t","ref":"app/org.t.Old/x86_64/1","options":"eol-rebase=app/org.t.New/x86_64/1"},
{"origin":"t","ref":"app/org.t.Twice/x86_64/1","options":"eol=gone,eol-rebase=app/org.t.Old/x86_64/1"},
{"origin":"t","ref":"app/org.t.Round/x86_64/1","options":"eol-rebase=app/org.t.Round/x86_64/1"},
{"origin":"t","ref":"app/org.t.Plain/x86_64/1","options":""}]"#;

#[test]
fn a_replaced_app_is_followed_to_the_one_that_takes_its_place() {
    let replaced = parse_replaced(REPLACED).unwrap();
    let at = |r: &str| end_of(&replaced, "t", r);
    assert_eq!(
        at("org.t.Old/x86_64/1").as_deref(),
        Some("app/org.t.New/x86_64/1")
    );
    assert_eq!(
        at("org.t.Twice/x86_64/1").as_deref(),
        Some("app/org.t.New/x86_64/1")
    );
    assert_eq!(at("org.t.Plain/x86_64/1"), None);
    // one that points at itself ends
    assert!(at("org.t.Round/x86_64/1").is_some());
    assert_eq!(end_of(&replaced, "other", "org.t.Old/x86_64/1"), None);
}

/// `remote-ls --updates` leaves a replaced app out, and `update` would move it all the same.
#[test]
fn a_replaced_app_waits_for_its_own_yes() {
    let replaced = parse_replaced(REPLACED).unwrap();
    let here = [
        listed("org.t.Old/x86_64/1", "user,current"),
        listed("org.t.Plain/x86_64/1", "user"),
    ];
    let mut apps = Vec::new();
    add_replaced(Inst::User, &mut apps, &here, &replaced);
    let [app] = &apps[..] else { panic!("{apps:?}") };
    assert_eq!(app.reference, "app/org.t.Old/x86_64/1");
    assert_eq!(app.moved.as_ref().unwrap().reference, "app/org.t.New/x86_64/1");
    assert_eq!(app.moved.as_ref().unwrap().id, "org.t.New");
    assert!(app.asks_more(), "a yes even when the new one asks for nothing");
    // already listed as waiting: marked, not listed twice
    add_replaced(Inst::User, &mut apps, &here, &replaced);
    assert_eq!(apps.len(), 1);
}

#[test]
fn a_held_back_app_is_left_out() {
    let patterns =
        parse_masks("  org.t.Masked\n  org.gnome.*\n  app/org.a.B/x86_64/beta\n  runtime/org.r.*\n");
    for (reference, held) in [
        ("app/org.t.Masked/x86_64/1", true),
        ("app/org.t.Masked2/x86_64/1", false),
        ("app/org.gnome.Maps/x86_64/stable", true),
        ("app/org.a.B/x86_64/beta", true),
        ("app/org.a.B/x86_64/stable", false),
        ("runtime/org.r.Platform/x86_64/1", true),
        ("app/org.r.App/x86_64/1", false),
    ] {
        assert_eq!(masked(&patterns, reference), held, "{reference}");
    }
}

/// Only a machine without `flatpak` has no Flatpak row.
#[test]
fn a_list_that_fails_is_an_error_not_no_flatpak() {
    let ran = |ok, stdout: &str| {
        Some(Output {
            ok,
            stdout: stdout.into(),
            stderr: "error: it broke\n".into(),
        })
    };
    assert_eq!(read_listed(false, None).map(|l| l.is_none()), Ok(true));
    assert!(read_listed(true, None).is_err(), "it hung");
    assert!(read_listed(true, ran(false, "")).is_err());
    assert!(read_listed(true, ran(true, "rubbish")).is_err());
    assert_eq!(
        read_listed(true, ran(true, "")).map(|l| l.map(|l| l.len())),
        Ok(Some(0))
    );
}

#[test]
fn names_and_versions_are_drawn_plain() {
    let waiting: Vec<Waiting> = serde_json::from_str(
        "[{\"name\":\"Ev\\u202eil\",\"application_id\":\"org.t.Old\",\"version\":\"2\\n3\",\"branch\":\"1\",\"origin\":\"t\",\"ref\":\"app/org.t.Old/x86_64/1\",\"commit\":\"abc\"}]",
    )
    .unwrap();
    let apps = join(Inst::User, waiting, &[listed("org.t.Old/x86_64/1", "user")]);
    assert_eq!((apps[0].name.as_str(), apps[0].to.as_str()), ("Evil", "2 3"));
}

#[test]
fn release_notes_are_drawn_plain() {
    assert_eq!(
        clean("Fixes\u{202e} a\u{200b} bug &amp;  more"),
        "Fixes a bug & more"
    );
}

const HOME_ALL: &str = "read and change everything in your home folder";

/// `info -m` and `remote-info -m` write out what can't be printed, and double a backslash.
/// GLib reads a tab or a carriage return around a section as nothing.
#[test]
fn white_space_flatpak_writes_out_hides_nothing() {
    // around a section a tab or form feed, at the end of every line a carriage return
    for (lead, after, end) in [
        ("", r"\x09", ""),
        ("", "", r"\x0D"),
        (r"\x09", "", ""),
        (r"\x0C", "", ""),
    ] {
        let new = [
            format!("{lead}[Context]{after}"),
            "shared=ipc;".into(),
            "filesystems=home;".into(),
            format!("{lead}[Session Bus Policy]{after}"),
            "org.freedesktop.Flatpak=talk".into(),
        ]
        .join(&format!("{end}\n"))
            + end;
        assert_eq!(
            words("", &printed(&new))[..2],
            [RUN_ANY.to_owned(), HOME_ALL.to_owned()],
            "{new:?}"
        );
    }
    assert_eq!(
        printed("a=\\\\x09 \\u2028\\U000E0001 \\x5Cn \\q"),
        "a=\\x09 \u{2028}\u{e0001} \\n \\q"
    );
}

#[test]
fn a_line_that_is_not_understood_is_asked() {
    for new in [
        "[Context]\nnonsense\n",
        "nonsense\n[Context]\n",
        "[Context] x\n",
        "x=1\n[Context]\n",
    ] {
        assert!(!words("", new).is_empty(), "{new:?}");
    }
    assert!(words("", "[Context]\n\n  # a comment\n\t\n").is_empty());
}

/// Only ASCII space is space to GLib: a key with a no-break space in it is another key.
#[test]
fn a_no_break_space_does_not_make_a_key_the_same() {
    let new = printed(
        "[Context]\nfilesystems=home;\n\\xA0filesystems=\n[Session Bus Policy]\norg.freedesktop.Flatpak=talk\norg.freedesktop.Flatpak\\xA0=none\n",
    );
    let found = words("", &new);
    assert_eq!(found[..2], [RUN_ANY.to_owned(), HOME_ALL.to_owned()]);
}

/// What was taken back again isn't something the installed version had.
#[test]
fn a_permission_taken_back_is_not_credited() {
    for (old, new, asked) in [
        (
            "sockets=session-bus;!session-bus;",
            "sockets=session-bus;",
            "talk to every program in your session",
        ),
        ("filesystems=home;!home;", "filesystems=home;", HOME_ALL),
        (
            "sockets=wayland;x11;if:x11:!has-wayland;",
            "sockets=wayland;x11;",
            "use X11, where it can watch other X11 windows and keys",
        ),
        (
            "sockets=wayland;",
            "sockets=wayland;x11;if:x11:!has-wayland;",
            "use X11, where it can watch other X11 windows and keys (unless has-wayland)",
        ),
        (
            "sockets=x11;if:x11:false;",
            "sockets=x11;if:x11:true;",
            "use X11, where it can watch other X11 windows and keys (if true)",
        ),
    ] {
        let (old, new) = (format!("[Context]\n{old}\n"), format!("[Context]\n{new}\n"));
        assert_eq!(words(&old, &new), [asked], "{old:?} {new:?}");
    }
    for (old, new) in [
        ("sockets=!session-bus;session-bus;", "sockets=session-bus;"),
        ("filesystems=!home;home;", "filesystems=home;"),
        ("sockets=x11;", "sockets=x11;if:x11:!has-wayland;"),
        (
            "sockets=x11;if:x11:!has-wayland;",
            "sockets=x11;if:x11:!has-wayland;",
        ),
        ("sockets=session-bus;", "sockets=session-bus;!session-bus;"),
        ("devices=all;", "devices=dri;if:dri:has-wayland;"),
    ] {
        let (old, new) = (format!("[Context]\n{old}\n"), format!("[Context]\n{new}\n"));
        assert!(words(&old, &new).is_empty(), "{old:?} {new:?}");
    }
    assert_eq!(
        words("[Policy a]\nb=v;!v;\n", "[Policy a]\nb=v;\n"),
        ["Policy a b: v"]
    );
}

/// `!x` takes back the plain `x` only. A condition given before it stays, in whatever order.
#[test]
fn a_permission_taken_back_keeps_its_conditions() {
    const X: &str = "session-bus";
    const NOT: &str = "!session-bus";
    const IF: &str = "if:session-bus:true";
    // what flatpak 1.18.4 makes of each: allowed outright, on a condition, or not at all
    for (items, plain, on_condition) in [
        ([X, NOT, IF], false, true),
        ([X, IF, NOT], false, true),
        ([NOT, X, IF], false, true),
        ([NOT, IF, X], true, false),
        ([IF, X, NOT], false, false),
        ([IF, NOT, X], true, false),
    ] {
        let perms = parse_perms(&format!("[Context]\nsockets={};\n", items.join(";")));
        let key = ("sockets".to_owned(), "session-bus".to_owned());
        assert_eq!(perms.flags.contains(&key), plain, "{items:?}");
        assert_eq!(
            perms.when.contains(&(key.0, key.1, "true".to_owned())),
            on_condition,
            "{items:?}"
        );
    }
    assert_eq!(
        words("", "[Context]\ndevices=if:all:true;!all;\n"),
        ["use every device, camera and microphone included (if true)"]
    );
}

/// flatpak reads its permissions from `[Context]` only.
#[test]
fn a_permission_in_another_section_is_not_credited() {
    assert_eq!(
        words(
            "[USB Devices]\nfilesystems=home;\n",
            "[Context]\nfilesystems=home;\n"
        ),
        [HOME_ALL]
    );
}

/// flatpak ends the path at the first `:`, and reads an ending it doesn't know as read and write.
#[test]
fn a_folder_is_read_as_flatpak_reads_it() {
    assert_eq!(words("", "[Context]\nfilesystems=home:x:ro;\n"), [HOME_ALL]);
    assert_eq!(
        words("", "[Context]\nfilesystems=~/a\\\\:b:ro;\n"),
        ["read ~/a:b"]
    );
}

fn named(ids: &[&str]) -> Vec<(String, String)> {
    ids.iter().map(|id| ((*id).to_owned(), "1".to_owned())).collect()
}

/// What flatpak 1.18 prints when it is asked without `-y` and has no terminal.
#[test]
fn flatpaks_own_word_on_a_replacement_is_read() {
    let out = "Looking for updates…\n\n\
Info: runtime org.t.Platform branch 1 is end-of-life, with reason:\n   Old.\n\n\
Info: app org.t.Old branch 1 is end-of-life, in favor of org.t.New branch 1\nReplace? [Y/n]: n\n";
    assert_eq!(favored(out, "org.t.Old", "1"), named(&["org.t.New"]));
    assert!(favored(out, "org.t.Old", "2").is_empty());
    assert!(favored(out, "org.t", "1").is_empty());
    // a remote's own words could say it too: every answer is kept
    let out = "   see\nInfo: app org.t.Old branch 1 is end-of-life, in favor of org.t.Good branch 1\n\
Info: app org.t.Old branch 1 is end-of-life, in favor of org.t.New branch 1\n\
Info: app org.t.Old branch 1 is end-of-life, in favor of org.t.New branch 1\n";
    assert_eq!(
        favored(out, "org.t.Old", "1"),
        named(&["org.t.Good", "org.t.New"])
    );
}

fn followed(steps: &[(&str, &[&str])]) -> Option<(Vec<String>, String)> {
    let asked = std::cell::RefCell::new(Vec::new());
    let found = futures::executor::block_on(follow("app/org.t.A/x86_64/1", |at: String, installed| {
        asked.borrow_mut().push(installed);
        let id = at.split('/').nth(1).unwrap();
        let next = steps.iter().find(|(from, _)| *from == id);
        std::future::ready(next.map(|(_, next)| named(next)))
    }));
    // only the first of them is installed
    assert!(
        asked
            .borrow()
            .iter()
            .enumerate()
            .all(|(i, &there)| there == (i == 0))
    );
    found
}

#[test]
fn a_replacement_is_followed_to_the_last_one() {
    assert_eq!(
        followed(&[("org.t.A", &[])]),
        Some((vec![], "app/org.t.A/x86_64/1".into()))
    );
    assert_eq!(
        followed(&[
            ("org.t.A", &["org.t.B"]),
            ("org.t.B", &["org.t.C"]),
            ("org.t.C", &[])
        ]),
        Some((
            vec!["org.t.B".into(), "org.t.C".into()],
            "app/org.t.C/x86_64/1".into()
        ))
    );
    // two answers, a circle, a step that can't be asked
    assert_eq!(followed(&[("org.t.A", &["org.t.B", "org.t.C"])]), None);
    assert_eq!(
        followed(&[("org.t.A", &["org.t.B"]), ("org.t.B", &["org.t.A"])]),
        None
    );
    assert_eq!(followed(&[("org.t.A", &["org.t.B"])]), None);
}

#[test]
fn a_chain_that_has_not_ended_says_nothing() {
    let ids: Vec<String> = (0..12).map(|i| format!("org.t.C{i}")).collect();
    let next: Vec<[&str; 1]> = ids[1..].iter().map(|id| [id.as_str()]).collect();
    let mut steps: Vec<(&str, &[&str])> = vec![("org.t.A", &next[0][..])];
    steps.extend((1..11).map(|i| (ids[i].as_str(), &next[i][..])));
    assert_eq!(followed(&steps), None);
}

/// The reason a remote gives comes first, and may look like the rebase itself.
#[test]
fn the_rebase_is_the_last_one_named() {
    let replaced = parse_replaced(
        r#"[{"origin":"t","ref":"org.t.Reason/x86_64/1","options":"eol=Moved,eol-rebase=app/org.t.Good/x86_64/1,eol-rebase=app/org.t.Evil/x86_64/1"}]"#,
    )
    .unwrap();
    assert_eq!(
        end_of(&replaced, "t", "org.t.Reason/x86_64/1").as_deref(),
        Some("app/org.t.Evil/x86_64/1")
    );
}

#[test]
fn one_remote_that_fails_leaves_the_others_answers() {
    let ask = |remote: String| async move {
        if remote == "gone" {
            Err(format!("{remote} didn't answer"))
        } else {
            Ok(format!("from {remote}"))
        }
    };
    let remotes = |names: &[&str]| names.iter().map(|n| (*n).to_owned()).collect::<Vec<_>>();
    let (answers, failed) = futures::executor::block_on(each(remotes(&["a", "gone", "b"]), ask));
    assert_eq!(answers, ["from a", "from b"]);
    assert_eq!(silent(answers.len(), failed), Ok(vec!["gone".to_owned()]));
    // nobody answered: that is a failed check, not an empty list
    let (answers, failed) = futures::executor::block_on(each(remotes(&["gone"]), ask));
    assert_eq!(
        silent(answers.len(), failed),
        Err("gone didn't answer".to_owned())
    );
    assert_eq!(silent(0, Vec::new()), Ok(Vec::new()), "no remote to ask");
}

#[test]
fn the_remotes_asked_are_the_ones_something_came_from() {
    let listed = vec![
        Listed {
            origin: "flathub".into(),
            ..listed("org.a/x86_64/stable", "")
        },
        Listed {
            origin: "other".into(),
            ..listed("org.b/x86_64/stable", "")
        },
    ];
    let inst = inst_of(&listed[0]).unwrap();
    // `flatpak remotes` leaves out the disabled ones: one that isn't there isn't asked
    let named = "flathub\nunused\n";
    assert_eq!(remotes_to_ask(named, inst, &listed), ["flathub"]);
}
