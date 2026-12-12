use super::*;
use std::ffi::OsString;
use std::os::unix::ffi::OsStringExt;

#[allow(clippy::type_complexity)]
fn magic_file(sections: &[(u32, &str, &[(u32, usize, &[u8], Option<&[u8]>, usize)])]) -> Vec<u8> {
    let mut out = b"MIME-Magic\0\n".to_vec();
    for (prio, mime, rules) in sections {
        out.extend(format!("[{prio}:{mime}]\n").as_bytes());
        for (indent, offset, value, mask, range) in *rules {
            if *indent > 0 {
                out.extend(indent.to_string().as_bytes());
            }
            out.extend(format!(">{offset}=").as_bytes());
            out.extend((value.len() as u16).to_be_bytes());
            out.extend(*value);
            if let Some(m) = mask {
                out.push(b'&');
                out.extend(*m);
            }
            if *range > 1 {
                out.extend(format!("+{range}").as_bytes());
            }
            out.push(b'\n');
        }
    }
    out
}

fn fixture() -> (tempfile::TempDir, MimeDb) {
    let dir = tempfile::tempdir().unwrap();
    let m = dir.path().join("mime");
    std::fs::create_dir_all(m.join("image")).unwrap();
    std::fs::write(
        m.join("globs2"),
        "# comment\n\
         50:image/png:*.png\n\
         50:application/json:*.json\n\
         50:application/schema+json:*.json\n\
         80:application/x-compressed-tar:*.tar.gz\n\
         50:application/gzip:*.gz\n\
         50:text/x-makefile:makefile\n\
         50:text/x-makefile:[Mm]akefile.*\n\
         60:text/x-c++src:*.C:cs\n\
         50:text/x-csrc:*.c\n\
         50:application/x-sharedlib:*.so.[0-9]*\n\
         50:text/x-readme:README*\n\
         50:application/x-old:*.old\n",
    )
    .unwrap();
    std::fs::write(
        m.join("magic"),
        magic_file(&[
            (50, "image/png", &[(0, 0, b"\x89PNG", None, 1)]),
            (
                60,
                "application/schema+json",
                &[(0, 0, b"{", None, 1), (1, 1, b"\"$schema\"", None, 8)],
            ),
            (40, "application/json", &[(0, 0, b"{", None, 1)]),
            (50, "application/gzip", &[(0, 0, b"\x1f\x8b", None, 1)]),
            (30, "image/x-masked", &[(0, 0, b"\xf0\x0f", Some(b"\xf0\x0f"), 1)]),
        ]),
    )
    .unwrap();
    std::fs::write(m.join("aliases"), "application/x-json application/json\n").unwrap();
    std::fs::write(
        m.join("subclasses"),
        "application/schema+json application/json\napplication/json application/javascript\n",
    )
    .unwrap();
    std::fs::write(m.join("generic-icons"), "application/json:text-x-script\n").unwrap();
    std::fs::write(
        m.join("image/png.xml"),
        r#"<?xml version="1.0"?><mime-type xmlns="x" type="image/png"><comment>PNG image</comment><comment xml:lang="de">PNG-Bild</comment></mime-type>"#,
    )
    .unwrap();
    // A more important directory that drops a type's globs and adds one.
    let user = dir.path().join("user/mime");
    std::fs::create_dir_all(&user).unwrap();
    std::fs::write(
        user.join("globs2"),
        "50:application/x-old:__NOGLOBS__\n50:text/x-mine:*.mine\n",
    )
    .unwrap();
    let db = MimeDb::from_dirs(&[user, m]);
    (dir, db)
}

fn name(db: &MimeDb, n: &str) -> Option<String> {
    db.by_name(OsStr::new(n)).map(|g| g.mime.to_string())
}

#[test]
fn names() {
    let (_d, db) = fixture();
    assert_eq!(name(&db, "a.PNG").as_deref(), Some("image/png"));
    assert_eq!(name(&db, "/some/dir/a.png").as_deref(), Some("image/png"));
    // The longest pattern wins at equal weight; the weight wins first.
    assert_eq!(
        name(&db, "x.tar.gz").as_deref(),
        Some("application/x-compressed-tar")
    );
    assert_eq!(name(&db, "x.gz").as_deref(), Some("application/gzip"));
    assert_eq!(name(&db, "Makefile").as_deref(), Some("text/x-makefile"));
    assert_eq!(name(&db, "makefile.am").as_deref(), Some("text/x-makefile"));
    assert_eq!(
        name(&db, "libz.so.1.3").as_deref(),
        Some("application/x-sharedlib")
    );
    assert_eq!(name(&db, "README.md").as_deref(), Some("text/x-readme"));
    // Case-sensitive: `.C` is C++, `.c` C.
    assert_eq!(name(&db, "a.C").as_deref(), Some("text/x-c++src"));
    assert_eq!(name(&db, "a.c").as_deref(), Some("text/x-csrc"));
    assert_eq!(name(&db, "nothing"), None);
    // __NOGLOBS__ in a more important directory removes the type's globs.
    assert_eq!(name(&db, "a.old"), None);
    assert_eq!(name(&db, "a.mine").as_deref(), Some("text/x-mine"));
}

#[test]
fn non_utf8_names() {
    let (_d, db) = fixture();
    let n = OsString::from_vec(b"caf\xe9.png".to_vec());
    assert_eq!(db.by_name(&n).unwrap().mime.as_str(), "image/png");
}

#[test]
fn json_tie_is_ambiguous_and_magic_decides() {
    let (_d, db) = fixture();
    let g = db.by_name(OsStr::new("a.json")).unwrap();
    assert!(g.ambiguous);
    assert_eq!(g.candidates.len(), 2);
    // xdg-mime's bug: it answered text/plain here. Plain JSON stays JSON.
    assert_eq!(
        db.guess(OsStr::new("a.json"), Some(b"{\"a\": 1}")).as_str(),
        "application/json"
    );
    assert_eq!(
        db.guess(OsStr::new("a.json"), Some(b"{ \"$schema\": \"x\" }"))
            .as_str(),
        "application/schema+json"
    );
    // Content that magic doesn't know: the first candidate, never text/plain.
    assert_eq!(
        db.guess(OsStr::new("a.json"), Some(b"[1, 2]")).as_str(),
        "application/json"
    );
    // Without content.
    assert_eq!(db.guess(OsStr::new("a.json"), None).as_str(), "application/json");
}

#[test]
fn content() {
    let (_d, db) = fixture();
    assert_eq!(db.by_content(b"\x89PNG\r\n").unwrap().as_str(), "image/png");
    assert_eq!(db.by_content(b"\xf5\x3f").unwrap().as_str(), "image/x-masked");
    assert!(db.by_content(b"hello").is_none());
    assert_eq!(
        db.guess(OsStr::new("noext"), Some(b"\x1f\x8b\x08")).as_str(),
        "application/gzip"
    );
    assert_eq!(
        db.guess(OsStr::new("noext"), Some(b"plain words\n")).as_str(),
        "text/plain"
    );
    assert_eq!(
        db.guess(OsStr::new("noext"), Some(b"\0\x01\x02")).as_str(),
        OCTET_STREAM
    );
    // An unambiguous name wins over content.
    assert_eq!(
        db.guess(OsStr::new("a.png"), Some(b"\x1f\x8b")).as_str(),
        "image/png"
    );
    assert!(db.sniff_len() >= 10);
}

#[test]
fn hierarchy_icons_comments() {
    let (_d, db) = fixture();
    let m = Mime::new;
    assert_eq!(db.unalias(&m("application/x-json")), m("application/json"));
    assert!(db.is_subclass(&m("application/schema+json"), &m("application/javascript")));
    assert!(db.is_subclass(&m("application/x-json"), &m("application/json")));
    assert!(db.is_subclass(&m("text/x-csrc"), &m("text/plain")));
    assert!(db.is_subclass(&m("image/png"), &m(OCTET_STREAM)));
    assert!(db.is_subclass(&m("image/png"), &m("image/*")));
    assert!(!db.is_subclass(&m("image/png"), &m("text/plain")));
    assert!(!db.is_subclass(&m(DIRECTORY), &m(OCTET_STREAM)));
    assert_eq!(db.icon(&m("image/png")), "image-png");
    assert_eq!(db.generic_icon(&m("image/png")), "image-x-generic");
    assert_eq!(db.generic_icon(&m("application/json")), "text-x-script");
    assert_eq!(db.comment(&m("image/png"), None).as_deref(), Some("PNG image"));
    assert_eq!(
        db.comment(&m("image/png"), Some("de")).as_deref(),
        Some("PNG-Bild")
    );
    assert_eq!(
        db.comment(&m("image/png"), Some("fr")).as_deref(),
        Some("PNG image")
    );
}

#[test]
fn shared_between_threads() {
    fn send_sync<T: Send + Sync>() {}
    send_sync::<MimeDb>();
}

/// The real shared-mime-info, when the environment points at one (`MIME_DIR`).
#[test]
fn system_database() {
    let Some(dir) = std::env::var_os("MIME_DIR") else {
        return;
    };
    let t = std::time::Instant::now();
    let db = MimeDb::from_dirs(&[PathBuf::from(dir)]);
    eprintln!("loaded {db:?} in {:?}", t.elapsed());
    let g = |n: &str, d: Option<&[u8]>| db.guess(OsStr::new(n), d).to_string();
    assert_eq!(g("a.json", Some(b"{\"a\": 1}")), "application/json");
    assert_eq!(g("a.png", None), "image/png");
    assert_eq!(g("x.tar.gz", None), "application/x-compressed-tar");
    assert_eq!(g("Makefile", None), "text/x-makefile");
    assert_eq!(g("a.nix", None), "text/x-nix");
    assert_eq!(g("a.rs", None), "text/rust");
    assert_eq!(g("noext", Some(b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR")), "image/png");
    assert_eq!(g("noext", Some(b"%PDF-1.7\n")), "application/pdf");
    assert_eq!(g("noext", Some(b"#!/bin/sh\necho hi\n")), "text/x-shellscript");
    assert_eq!(
        db.comment(&Mime::new("image/png"), None).as_deref(),
        Some("PNG image")
    );
    // 10,000 names in well under F0's 400 ms.
    let names: Vec<String> = (0..10_000)
        .map(|i| {
            format!(
                "file-{i}.{}",
                ["rs", "png", "json", "tar.gz", "txt", "nix", "c", "md"][i % 8]
            )
        })
        .collect();
    let t = std::time::Instant::now();
    for n in &names {
        std::hint::black_box(db.by_name(OsStr::new(n)));
    }
    let took = t.elapsed();
    eprintln!("10k names: {took:?}");
    assert!(took < std::time::Duration::from_millis(400));
}
