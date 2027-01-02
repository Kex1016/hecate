//! What a calendar server, an address or a hand-edited file says must not end the shell, fill its
//! memory, or cost the accounts.

use super::*;

/// A server's colour is its text, cut to seven characters, not bytes.
#[test]
fn a_colour_with_wide_characters_is_no_colour() {
    for bad in ["#aééé", "#ééééé", "#aééé a", "", "#12345", "1234567"] {
        assert_eq!(calendar_ink(bad), haiiro_iced::Ink::Foam, "{bad}");
    }
    assert_eq!(calendar_ink("#eb6f92"), haiiro_iced::Ink::Love);
    assert_eq!(calendar_ink("#eb6f92ff"), haiiro_iced::Ink::Love);
}

#[test]
fn only_a_colour_is_kept_from_a_server() {
    let colour = |c: &str| {
        let xml = format!(
            r#"<d:multistatus xmlns:d="DAV:" xmlns:c="urn:ietf:params:xml:ns:caldav" xmlns:a="http://apple.com/ns/ical/">
<d:response><d:href>/me/cal/</d:href><d:propstat><d:prop>
<d:resourcetype><d:collection/><c:calendar/></d:resourcetype>
<a:calendar-color>{c}</a:calendar-color>
</d:prop><d:status>HTTP/1.1 200 OK</d:status></d:propstat></d:response></d:multistatus>"#
        );
        parse_calendars(&xml, "https://dav.example/")[0].color.clone()
    };
    assert_eq!(colour("#112233FF"), "#112233");
    assert_eq!(colour("#a1b2c3"), "#a1b2c3");
    assert_eq!(colour("#aééé"), "");
    assert_eq!(colour("red"), "");
}

#[test]
fn a_percent_before_a_wide_character_is_text() {
    assert_eq!(percent_decode("a%20b"), "a b");
    assert_eq!(percent_decode("%aé"), "%aé");
    assert_eq!(percent_decode("%é"), "%é");
    assert_eq!(percent_decode("50%"), "50%");
    assert_eq!(percent_decode("%+1"), "%+1");
}

#[test]
fn a_damaged_time_is_no_time() {
    for bad in [
        "2026-12-0é09:15:04.000Z",
        "2026-1é-08T09:15:04",
        "ééééééééééééééééé",
    ] {
        assert_eq!(when(bad), "", "{bad}");
    }
    assert_eq!(when("2020-03-08T09:15:04.000Z"), "8 mar");
}

/// The form waits for an answer, so a panic on the way leaves it busy for good.
#[tokio::test]
async fn an_address_with_a_wide_host_is_answered() {
    let r = add_ics(String::new(), "https://ünïcode.invalid/cal.ics".into()).await;
    assert!(r.is_err(), "{r:?}");
}

#[tokio::test]
async fn an_answer_without_an_end_is_cut_off() {
    let started = std::time::Instant::now();
    let (code, out) = run(&["sh", "-c", "head -c 100000000 /dev/zero; echo end"], "").await;
    assert_ne!(code, 0);
    assert!(out.is_empty(), "{} bytes kept", out.len());
    assert!(started.elapsed() < std::time::Duration::from_secs(20));
    let (code, out) = run(&["cat"], "small").await;
    assert_eq!((code, out.as_str()), (0, "small"));
}

const MINE: &str =
    "# mine\n[[account]]\nid = 'work'\nkind = \"caldav\"\nname = \"work\"\nurl = \"https://dav.example/\"\n";

/// Valid TOML that this page can't read whole: writing the shorter list would lose an account.
#[test]
fn a_file_that_is_not_read_whole_is_not_written_over() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("calendars.toml");
    let new = Account {
        id: "ics-1".into(),
        kind: "ics".into(),
        ..Account::default()
    };
    for text in [MINE.as_bytes(), b"[[account]]\nid = \"\xff\"\n"] {
        std::fs::write(&path, text).unwrap();
        assert!(save_to(&path, std::slice::from_ref(&new)).is_err());
        assert_eq!(std::fs::read(&path).unwrap(), text);
    }
    // its own files, an empty one and none at all are
    for text in [
        Some(to_toml(&[new.clone(), new.clone()])),
        Some(String::new()),
        None,
    ] {
        let _ = std::fs::remove_file(&path);
        if let Some(text) = text {
            std::fs::write(&path, text).unwrap();
        }
        save_to(&path, std::slice::from_ref(&new)).unwrap();
        assert_eq!(load_from(&path).len(), 1);
    }
}

#[test]
fn a_failed_save_leaves_the_file_and_says_so() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("calendars.toml");
    std::fs::write(&path, to_toml(&[])).unwrap();
    std::fs::set_permissions(&path, std::os::unix::fs::PermissionsExt::from_mode(0o444)).unwrap();
    assert!(save_to(&path, &[Account::default()]).is_err());
    assert_eq!(std::fs::read_to_string(&path).unwrap(), to_toml(&[]));
}

#[test]
fn a_webcal_address_is_asked_for_over_https() {
    assert_eq!(
        web_address(" WebCal://a.example/x.ics "),
        "https://a.example/x.ics"
    );
    assert_eq!(web_address("http://a.example/x"), "http://a.example/x");
    assert_eq!(web_address("webcal:/ö"), "webcal:/ö");
}

/// JSON leaves DEL bare and TOML refuses it: the whole file would be unreadable.
#[test]
fn a_pasted_del_character_keeps_the_file_readable() {
    let account = Account {
        id: "a".into(),
        kind: "ics".into(),
        name: "x\u{7f}y".into(),
        calendars: vec![Calendar {
            components: vec!["V\u{7f}".into()],
            ..Calendar::default()
        }],
        ..Account::default()
    };
    let text = to_toml(&[account]);
    let doc: toml::Value = toml::from_str(&text).unwrap();
    assert_eq!(doc["account"][0]["name"].as_str(), Some("x\u{7f}y"));
    let (accounts, whole) = read(&text);
    assert!(whole);
    assert_eq!(accounts[0].name, "x\u{7f}y");
}
