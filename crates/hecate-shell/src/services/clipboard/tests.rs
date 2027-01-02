use std::os::fd::AsFd;
use std::sync::Arc;
use std::time::Duration;

use serde_json::json;
use wayland_client::Connection;
use wayland_client::globals::registry_queue_init;
use wayland_client::protocol::wl_seat;

use super::select::{self, Plan};
use super::store::{Copy, Kind, Limits, Store};
use super::*;
use crate::services::hub::{Handle, configure};
use crate::services::testing;

fn text(time: u64, s: &str) -> Copy {
    Copy {
        kind: Kind::Text,
        time,
        preview: s.to_owned(),
        dimensions: None,
        parts: vec![("text/plain;charset=utf-8".into(), s.as_bytes().to_vec())],
    }
}

fn strings(v: &[&str]) -> Vec<String> {
    v.iter().map(|s| s.to_string()).collect()
}

const LIMITS: Limits = Limits { max: 200, days: 7 };

#[test]
fn the_store_keeps_entries_newest_first_and_reopens() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("clip");
    let mut s = Store::open(&path).unwrap();
    let a = s.add(text(100, "one"), LIMITS).unwrap().unwrap();
    let b = s.add(text(200, "two"), LIMITS).unwrap().unwrap();
    assert_eq!(s.entries().iter().map(|e| e.id).collect::<Vec<_>>(), vec![b, a]);
    assert_eq!(s.read(a).unwrap()[0].1, b"one");
    drop(s);

    let s = Store::open(&path).unwrap();
    assert_eq!(s.entries().len(), 2);
    assert_eq!(s.entries()[0].preview, "two");

    use std::os::unix::fs::PermissionsExt;
    let mode = |p: &std::path::Path| std::fs::metadata(p).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode(&path), 0o700, "the directory is the user's alone");
    for f in std::fs::read_dir(&path).unwrap().flatten() {
        assert_eq!(mode(&f.path()), 0o600, "{:?}", f.path());
    }
}

#[test]
fn the_same_content_moves_up_instead_of_repeating() {
    let dir = tempfile::tempdir().unwrap();
    let mut s = Store::open(dir.path()).unwrap();
    let a = s.add(text(100, "same"), LIMITS).unwrap().unwrap();
    s.add(text(150, "other"), LIMITS).unwrap();
    s.set_pinned(a, true).unwrap();
    let again = s.add(text(300, "same"), LIMITS).unwrap().unwrap();
    assert_eq!(again, a);
    assert_eq!(s.entries().len(), 2);
    assert_eq!(s.entries()[0].id, a);
    assert!(s.entries()[0].pinned, "the pin survives");
    assert_eq!(s.entries()[0].time, 300);
}

#[test]
fn limits_cut_the_oldest_unpinned_and_spare_pins() {
    let dir = tempfile::tempdir().unwrap();
    let mut s = Store::open(dir.path()).unwrap();
    let limits = Limits { max: 3, days: 7 };
    let first = s.add(text(1000, "first"), limits).unwrap().unwrap();
    s.set_pinned(first, true).unwrap();
    for (i, t) in ["a", "b", "c", "d", "e"].iter().enumerate() {
        s.add(text(2000 + i as u64, t), limits).unwrap();
    }
    let previews: Vec<&str> = s.entries().iter().map(|e| e.preview.as_str()).collect();
    // The pinned one is not counted and not cut; of the others the newest three stay.
    assert_eq!(previews, vec!["e", "d", "c", "first"]);
    let files = std::fs::read_dir(dir.path())
        .unwrap()
        .flatten()
        .filter(|f| f.file_name().to_string_lossy().ends_with(".blob"))
        .count();
    assert_eq!(files, 4, "cut entries take their files with them");
}

#[test]
fn entries_expire_after_their_days_unless_pinned() {
    let dir = tempfile::tempdir().unwrap();
    let mut s = Store::open(dir.path()).unwrap();
    let day = 86_400_000;
    let old = s.add(text(10 * day, "old"), LIMITS).unwrap().unwrap();
    let pinned = s.add(text(10 * day + 1, "old pinned"), LIMITS).unwrap().unwrap();
    s.set_pinned(pinned, true).unwrap();
    s.add(text(18 * day, "fresh"), LIMITS).unwrap();
    // Adding "fresh" pruned at its own time: 18 - 7 = 11 days, so both old ones were past it.
    assert!(s.get(old).is_none());
    assert!(s.get(pinned).is_some());
    assert_eq!(s.entries().len(), 2);
    // The hourly prune: "fresh" is 8 days old at day 26.
    assert!(s.prune_and_save(26 * day, LIMITS).unwrap());
    assert_eq!(s.entries().len(), 1);
    assert!(s.get(pinned).is_some());
}

#[test]
fn delete_clear_and_pin() {
    let dir = tempfile::tempdir().unwrap();
    let mut s = Store::open(dir.path()).unwrap();
    let a = s.add(text(1, "a"), LIMITS).unwrap().unwrap();
    let b = s.add(text(2, "b"), LIMITS).unwrap().unwrap();
    let c = s.add(text(3, "c"), LIMITS).unwrap().unwrap();
    assert!(s.set_pinned(a, true).unwrap());
    assert!(!s.set_pinned(a, true).unwrap(), "no change, no write");
    assert!(s.delete(b).unwrap());
    assert!(!s.delete(b).unwrap());
    s.clear(false).unwrap();
    assert_eq!(s.entries().iter().map(|e| e.id).collect::<Vec<_>>(), vec![a]);
    assert!(s.get(c).is_none());
    s.clear(true).unwrap();
    assert!(s.entries().is_empty());
    let left: Vec<_> = std::fs::read_dir(dir.path()).unwrap().flatten().collect();
    assert_eq!(left.len(), 1, "only the index is left: {left:?}");
}

#[test]
fn a_damaged_or_hostile_index_costs_the_history_not_the_service() {
    let dir = tempfile::tempdir().unwrap();
    let mut s = Store::open(dir.path()).unwrap();
    s.add(text(1, "kept"), LIMITS).unwrap();
    drop(s);
    // An entry naming a file outside the directory, and one whose blob is gone.
    let index = std::fs::read_to_string(dir.path().join("index.json")).unwrap();
    let mut v: serde_json::Value = serde_json::from_str(&index).unwrap();
    let mut evil = v["entries"][0].clone();
    evil["id"] = json!(50);
    evil["parts"][0]["file"] = json!("../../etc/passwd");
    let mut gone = v["entries"][0].clone();
    gone["id"] = json!(51);
    gone["parts"][0]["file"] = json!("51-0.blob");
    v["entries"].as_array_mut().unwrap().extend([evil, gone]);
    std::fs::write(dir.path().join("index.json"), v.to_string()).unwrap();
    // A blob nobody names.
    std::fs::write(dir.path().join("99-0.blob"), "stray").unwrap();

    let s = Store::open(dir.path()).unwrap();
    assert_eq!(s.entries().len(), 1);
    assert!(!dir.path().join("99-0.blob").exists(), "orphans are swept");

    drop(s);
    std::fs::write(dir.path().join("index.json"), "{ not json").unwrap();
    let s = Store::open(dir.path()).unwrap();
    assert!(s.entries().is_empty());
    assert!(dir.path().join("index.json.bad").exists());
}

#[test]
fn types_are_chosen_files_then_text_then_image() {
    let p = |offered: &[&str]| select::plan(&strings(offered));
    // a name is the program's own text, cut nowhere
    assert!(p(&["abcde€x"]).is_none());
    assert_eq!(
        p(&[
            "text/plain",
            "text/html",
            "text/uri-list",
            "x-special/gnome-copied-files",
            "application/x-kde-cutselection"
        ]),
        Some(Plan {
            kind: Kind::Uris,
            mimes: strings(&[
                "text/uri-list",
                "x-special/gnome-copied-files",
                "application/x-kde-cutselection"
            ]),
        })
    );
    assert_eq!(
        p(&["text/html", "image/png", "UTF8_STRING", "text/plain"]),
        Some(Plan {
            kind: Kind::Text,
            mimes: strings(&["text/plain"]),
        }),
        "text beats the picture of it"
    );
    assert_eq!(
        p(&["text/plain;charset=utf-8", "text/plain"]).unwrap().mimes,
        strings(&["text/plain;charset=utf-8"])
    );
    assert_eq!(
        p(&["image/jpeg", "image/png", "text/html"]).unwrap().mimes,
        strings(&["image/png"])
    );
    assert_eq!(
        p(&["text/html", "image/webp"]).unwrap().mimes,
        strings(&["image/webp"])
    );
    assert_eq!(p(&["text/html", "application/x-foo"]), None);
    assert_eq!(p(&[]), None);
}

#[test]
fn secrets_and_ignored_apps_are_recognised() {
    assert!(select::has_secret_hint(&strings(&[
        "text/plain",
        "X-KDE-PasswordManagerHint"
    ])));
    assert!(!select::has_secret_hint(&strings(&["text/plain"])));
    assert!(select::is_secret_value(b"secret"));
    assert!(select::is_secret_value(b" Secret\n"));
    assert!(!select::is_secret_value(b""));
    assert!(!select::is_secret_value(b"public"));
    assert!(select::hint_allows(b"public"));
    assert!(!select::hint_allows(b"secret"));
    assert!(!select::hint_allows(b""), "an empty read fails closed");
    assert!(!select::hint_allows(b" \n"));

    let list = strings(&["keepassxc", " Bitwarden "]);
    assert!(select::ignored(Some("org.keepassxc.KeePassXC"), &list));
    assert!(select::ignored(Some("bitwarden"), &list));
    assert!(!select::ignored(Some("kitty"), &list));
    assert!(!select::ignored(None, &list));
    assert!(!select::ignored(Some("anything"), &strings(&["", "  "])));
}

#[test]
fn what_is_built_from_a_read() {
    let plan = |kind, mimes: &[&str]| Plan {
        kind,
        mimes: strings(mimes),
    };
    let t = plan(Kind::Text, &["text/plain"]);
    let c = select::build(
        &t,
        vec![("text/plain".into(), b"  hello \n\n  world  ".to_vec())],
        5,
    )
    .unwrap();
    assert_eq!(c.preview, "hello world");
    assert!(select::build(&t, vec![("text/plain".into(), b" \n\t".to_vec())], 5).is_none());
    assert!(select::build(&t, vec![], 5).is_none());
    let long = "x".repeat(500);
    assert_eq!(
        select::build(&t, vec![("text/plain".into(), long.into_bytes())], 5)
            .unwrap()
            .preview
            .len(),
        200
    );

    let u = plan(Kind::Uris, &["text/uri-list"]);
    let list = b"# comment\r\nfile:///home/me/My%20Pics/a%20b.png\r\nfile:///srv/dir/\r\n";
    let c = select::build(&u, vec![("text/uri-list".into(), list.to_vec())], 5).unwrap();
    assert_eq!(c.preview, "a b.png, dir");
    assert!(select::build(&u, vec![("text/uri-list".into(), b"# nothing\r\n".to_vec())], 5).is_none());

    let i = plan(Kind::Image, &["image/png"]);
    let c = select::build(&i, vec![("image/png".into(), tiny_png(7, 3))], 5).unwrap();
    assert_eq!(c.dimensions, Some((7, 3)));
    assert_eq!(c.preview, "image 7×3");
    assert!(select::build(&i, vec![("image/png".into(), vec![])], 5).is_none());
}

#[test]
fn text_goes_back_under_every_alias() {
    let types = select::offer_types(Kind::Text, &strings(&["text/plain"]));
    assert!(types.contains(&"UTF8_STRING".to_string()));
    assert!(types.contains(&"text/plain;charset=utf-8".to_string()));
    assert_eq!(types.iter().filter(|t| t.as_str() == "text/plain").count(), 1);
    let img = select::offer_types(Kind::Image, &strings(&["image/png"]));
    assert_eq!(img, strings(&["image/png"]));
}

#[test]
fn settings_come_from_the_clipboard_section() {
    let mut c = Config::default();
    assert_eq!(
        Settings::from_config(&c),
        Settings {
            limits: Limits { max: 200, days: 7 },
            ignore: default_ignore(),
            keep: true,
            skip_secrets: true,
            forget_on_lock: false,
        }
    );
    c.clipboard.keep = false;
    c.clipboard.skip_secrets = false;
    c.clipboard.forget_on_lock = true;
    let s = Settings::from_config(&c);
    assert!(!s.keep && !s.skip_secrets && s.forget_on_lock);
    c.clipboard.max = 50;
    c.clipboard.days = 30;
    c.clipboard.ignore = strings(&["foo"]);
    let s = Settings::from_config(&c);
    assert_eq!(s.limits, Limits { max: 50, days: 30 });
    assert_eq!(s.ignore, strings(&["foo"]));
    c.clipboard.max = 0;
    c.clipboard.days = 0;
    c.clipboard.ignore = vec![];
    let s = Settings::from_config(&c);
    assert_eq!(s.limits.max, 1, "at least one entry");
    assert_eq!(s.limits.days, 1, "at least a day");
    assert!(s.ignore.is_empty(), "an empty list ignores nothing");
}

fn tiny_png(w: u32, h: u32) -> Vec<u8> {
    let mut out = Vec::new();
    let mut enc = png::Encoder::new(&mut out, w, h);
    enc.set_color(png::ColorType::Rgba);
    enc.set_depth(png::BitDepth::Eight);
    let mut writer = enc.write_header().unwrap();
    writer
        .write_image_data(&vec![200u8; (w * h * 4) as usize])
        .unwrap();
    writer.finish().unwrap();
    out
}

/// A second client that copies: offers the types and serves them until another client
/// replaces the selection. Returns once the selection is set.
fn copy(items: &[(&str, Vec<u8>)]) {
    let items: Vec<(String, Vec<u8>)> = items.iter().map(|(m, b)| (m.to_string(), b.clone())).collect();
    let (ready_tx, ready_rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let conn = Connection::connect_to_env().expect("a Wayland socket");
        let (globals, mut queue) = registry_queue_init::<Wl>(&conn).unwrap();
        let qh = queue.handle();
        let manager: Manager = globals.bind(&qh, 1..=1, ()).unwrap();
        let seat: wl_seat::WlSeat = globals.bind(&qh, 1..=1, ()).unwrap();
        let device = manager.get_data_device(&seat, &qh, ());
        let source = manager.create_data_source(&qh, ());
        let mut wl = Wl::default();
        for (m, b) in &items {
            source.offer(m.clone());
            wl.payload.push((m.clone(), Arc::new(b.clone())));
        }
        device.set_selection(Some(&source));
        conn.flush().unwrap();
        ready_tx.send(()).unwrap();
        while !wl.source_cancelled && !wl.finished {
            if queue.blocking_dispatch(&mut wl).is_err() {
                break;
            }
        }
    });
    ready_rx
        .recv_timeout(Duration::from_secs(5))
        .expect("the copy was set");
}

/// What a third client reads as the current selection, in `mime`.
async fn paste(mime: &str) -> Option<Vec<u8>> {
    let conn = Connection::connect_to_env().ok()?;
    let (globals, mut queue) = registry_queue_init::<Wl>(&conn).ok()?;
    let qh = queue.handle();
    let manager: Manager = globals.bind(&qh, 1..=1, ()).ok()?;
    let seat: wl_seat::WlSeat = globals.bind(&qh, 1..=1, ()).ok()?;
    let _device = manager.get_data_device(&seat, &qh, ());
    let mut wl = Wl::default();
    queue.roundtrip(&mut wl).ok()?;
    queue.roundtrip(&mut wl).ok()?;
    let selected = wl.selection.take()??;
    let (rx, tx) = wl::pipe().ok()?;
    selected.offer.receive(mime.to_owned(), tx.as_fd());
    drop(tx);
    conn.flush().ok()?;
    // The source (the service) answers from its own loop, which dispatches meanwhile.
    wl::read_all(rx, 1 << 20, Duration::from_secs(5)).await.ok()
}

async fn wait(h: &Handle<Clipboard>, f: impl Fn(&State) -> bool) -> Arc<State> {
    h.wait_for(Duration::from_secs(8), f)
        .await
        .unwrap_or_else(|| panic!("timed out; state: {:?}", h.state()))
}

/// The service against a headless hecate (`HECATE_TEST_COMPOSITOR`): what it keeps, what it
/// refuses, putting an entry back, pinning, limits and the pause while locked.
#[tokio::test(flavor = "multi_thread")]
#[allow(clippy::await_holding_lock)]
async fn keeps_the_history() {
    // the bus first: starting it takes ENV_LOCK itself
    let Some(bus) = testing::bus() else { return };
    let _env = crate::services::claude::ENV_LOCK
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    if !bus.compositor {
        eprintln!("no HECATE_TEST_COMPOSITOR: skipping the clipboard service test");
        return;
    }
    let mut config = Config::default();
    config.clipboard.max = 4;
    config.clipboard.ignore = strings(&["zzz"]);
    configure(&Arc::new(config));

    let h = Handle::<Clipboard>::get();
    let s = wait(&h, |s| s.status == Status::Ready).await;
    assert!(s.entries.is_empty(), "starts empty: {s:?}");

    // Text, with an HTML flavour that is not kept.
    copy(&[
        ("text/plain;charset=utf-8", b"hello world".to_vec()),
        ("text/html", b"<b>hello world</b>".to_vec()),
    ]);
    let s = wait(&h, |s| s.entries.len() == 1).await;
    let hello = s.entries[0].clone();
    assert_eq!(hello.kind, Kind::Text);
    assert_eq!(hello.preview, "hello world");
    assert_eq!(hello.mime, "text/plain;charset=utf-8");
    assert_eq!(std::fs::read(&hello.path).unwrap(), b"hello world");

    // A password manager's copy is not kept; one whose hint says something else is.
    copy(&[
        ("text/plain;charset=utf-8", b"hunter2".to_vec()),
        (select::SECRET_HINT, b"secret".to_vec()),
    ]);
    copy(&[
        ("text/plain;charset=utf-8", b"not a secret".to_vec()),
        (select::SECRET_HINT, b"public".to_vec()),
    ]);
    let s = wait(&h, |s| s.entries.len() == 2).await;
    assert_eq!(s.entries[0].preview, "not a secret");
    assert!(
        s.entries.iter().all(|e| e.preview != "hunter2"),
        "a secret was kept: {s:?}"
    );
    for e in &s.entries {
        assert!(!std::fs::read(&e.path).unwrap().starts_with(b"hunter2"));
    }

    // An image, and files.
    copy(&[("image/png", tiny_png(4, 2)), ("text/html", b"<img>".to_vec())]);
    let s = wait(&h, |s| s.entries.len() == 3).await;
    assert_eq!(s.entries[0].kind, Kind::Image);
    assert_eq!(s.entries[0].dimensions, Some((4, 2)));
    copy(&[
        ("text/uri-list", b"file:///home/me/a%20b.txt\r\n".to_vec()),
        (
            "x-special/gnome-copied-files",
            b"cut\nfile:///home/me/a%20b.txt".to_vec(),
        ),
        ("text/plain;charset=utf-8", b"/home/me/a b.txt".to_vec()),
    ]);
    let s = wait(&h, |s| s.entries.len() == 4).await;
    assert_eq!(s.entries[0].kind, Kind::Uris);
    assert_eq!(s.entries[0].preview, "a b.txt");

    // Putting back: the service becomes the source, under every text alias, and does not
    // record its own selection again.
    h.send(Command::Select(hello.id));
    let s = wait(&h, |s| s.entries[0].id == hello.id).await;
    assert_eq!(s.entries.len(), 4);
    assert_eq!(paste("UTF8_STRING").await.as_deref(), Some(&b"hello world"[..]));
    assert_eq!(paste("text/plain").await.as_deref(), Some(&b"hello world"[..]));
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(h.state().entries.len(), 4, "its own selection is not a new entry");
    // Files go back with the cut marker.
    let files = s.entries.iter().find(|e| e.kind == Kind::Uris).unwrap().id;
    h.send(Command::Select(files));
    wait(&h, |s| s.entries[0].id == files).await;
    assert_eq!(
        paste("x-special/gnome-copied-files").await.as_deref(),
        Some(&b"cut\nfile:///home/me/a%20b.txt"[..])
    );

    // Pins survive the limit (max 4 unpinned).
    h.send(Command::Pin(hello.id, true));
    wait(&h, |s| s.entries.iter().any(|e| e.id == hello.id && e.pinned)).await;
    for n in 0..5 {
        copy(&[("text/plain;charset=utf-8", format!("filler {n}").into_bytes())]);
        wait(&h, |s| {
            s.entries.iter().any(|e| e.preview == format!("filler {n}"))
        })
        .await;
    }
    let s = h.state();
    assert_eq!(s.entries.len(), 5, "four unpinned and the pin: {s:?}");
    assert!(s.entries.iter().any(|e| e.id == hello.id && e.pinned));
    assert!(s.entries.iter().all(|e| e.preview != "filler 0"));

    // Locked: nothing is kept.
    set_locked(true);
    wait(&h, |s| s.paused).await;
    copy(&[("text/plain;charset=utf-8", b"while locked".to_vec())]);
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert!(h.state().entries.iter().all(|e| e.preview != "while locked"));
    set_locked(false);
    wait(&h, |s| !s.paused).await;

    // Delete one, clear the rest but the pin, then clear that too.
    let victim = h.state().entries[0].id;
    h.send(Command::Delete(victim));
    wait(&h, |s| s.entries.iter().all(|e| e.id != victim)).await;
    h.send(Command::Clear {
        include_pinned: false,
    });
    let s = wait(&h, |s| s.entries.len() == 1).await;
    assert_eq!(s.entries[0].id, hello.id);
    h.send(Command::Clear { include_pinned: true });
    wait(&h, |s| s.entries.is_empty()).await;

    // The privacy switches. A change reaches the running service a moment later.
    let set = async |keep: bool, skip_secrets: bool, forget_on_lock: bool| {
        let mut c = Config::default();
        c.clipboard.max = 4;
        c.clipboard.keep = keep;
        c.clipboard.skip_secrets = skip_secrets;
        c.clipboard.forget_on_lock = forget_on_lock;
        configure(&Arc::new(c));
        tokio::time::sleep(Duration::from_millis(300)).await;
    };
    let previews = || -> Vec<String> { h.state().entries.iter().map(|e| e.preview.clone()).collect() };

    // Told to keep nothing: nothing new is kept.
    set(false, true, false).await;
    copy(&[("text/plain;charset=utf-8", b"not kept".to_vec())]);
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert_eq!(previews(), Vec::<String>::new());

    // Told to keep secrets too.
    set(true, false, false).await;
    copy(&[
        ("text/plain;charset=utf-8", b"hunter3".to_vec()),
        (select::SECRET_HINT, b"secret".to_vec()),
    ]);
    wait(&h, |s| s.entries.len() == 1).await;
    assert_eq!(previews(), ["hunter3"]);

    // A lock keeps the history as it is, unless it is told to forget it.
    set_locked(true);
    wait(&h, |s| s.paused).await;
    set_locked(false);
    wait(&h, |s| !s.paused).await;
    assert_eq!(previews(), ["hunter3"]);

    set(true, true, true).await;
    copy(&[("text/plain;charset=utf-8", b"to forget".to_vec())]);
    wait(&h, |s| s.entries.len() == 2).await;
    let forgotten = h.state().entries[0].path.clone();
    let secret = h.state().entries[1].id;
    h.send(Command::Pin(secret, true));
    wait(&h, |s| s.entries.iter().any(|e| e.pinned)).await;
    set_locked(true);
    wait(&h, |s| s.paused && s.entries.len() == 1).await;
    assert_eq!(previews(), ["hunter3"], "only the pinned entry stays");
    assert!(!forgotten.exists(), "its bytes are gone from the disk");
    let index = std::fs::read_to_string(forgotten.parent().unwrap().join("index.json")).unwrap();
    assert!(!index.contains("to forget"), "{index}");
    set_locked(false);
    wait(&h, |s| !s.paused).await;
    h.send(Command::Clear { include_pinned: true });
    wait(&h, |s| s.entries.is_empty()).await;
}
