use super::*;

#[test]
fn reads_a_sync() {
    let out = "INFO Downloading\n::status 0\n::photos\n/p/b.jpg\n/p/.converted/a.heic.jpg\n\n";
    let (ok, log, photos) = read_sync(out);
    assert!(ok);
    assert!(log.contains("Downloading"));
    assert_eq!(photos.unwrap(), ["/p/b.jpg", "/p/.converted/a.heic.jpg"]);
    let (ok, _, photos) = read_sync("boom\n");
    assert!(!ok);
    assert!(photos.is_none());
}

#[test]
fn failures_say_what_to_do() {
    assert_eq!(
        failure("ERROR Two-factor authentication required", "Trip").0,
        "signIn"
    );
    assert_eq!(
        failure("KeyError: 'Trip'", "Trip"),
        ("error".into(), "no album called Trip".into())
    );
    assert_eq!(failure("one\nlast words\n::status 1", "").1, "last words");
}

#[test]
fn lists_albums() {
    assert_eq!(
        albums("Albums:\nAll Photos\n  Trip \n\n").unwrap(),
        ["All Photos", "Trip"]
    );
    assert!(albums("Invalid email/password").is_none());
}

#[test]
fn the_apple_id_comes_from_the_icloud_calendar() {
    let toml = "[[account]]\nid = \"a\"\nkind = \"caldav\"\nuser = \"x@y\"\n\n[[account]]\nid = \"b\"\nkind = \"icloud\"\nuser = \"me@icloud.com\"\n";
    assert_eq!(icloud_user(toml), "me@icloud.com");
    assert_eq!(icloud_user(""), "");
}

#[test]
fn active_needs_wallpaper_mode_an_album_and_an_id() {
    let mut c = Config::default();
    let mut s = State::default();
    configure(&mut s, &c, "me@icloud.com");
    assert!(!s.active);
    c.background.mode = "wallpaper".into();
    c.background.source = "icloudAlbum".into();
    c.background.album = "Trip".into();
    assert!(configure(&mut s, &c, "me@icloud.com"));
    assert!(s.active);
    assert_eq!(s.apple_id, "me@icloud.com");
    c.apple.apple_id = "other@me.com".into();
    configure(&mut s, &c, "me@icloud.com");
    assert_eq!(s.apple_id, "other@me.com");
    s.photos = vec!["/a".into()];
    c.background.album = "Other".into();
    assert!(configure(&mut s, &c, ""));
    assert!(s.photos.is_empty());
    assert!(album_dir("a/b").ends_with("iCloud/a_b"));
}

#[test]
fn next_is_never_the_one_showing() {
    let photos = vec!["/a".to_owned(), "/b".to_owned()];
    for seed in 0..6 {
        assert_eq!(pick_next(&photos, "/a", seed).unwrap(), "/b");
    }
    assert!(pick_next(&[], "/a", 1).is_none());
}
