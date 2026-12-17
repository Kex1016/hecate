use super::*;

fn item(name: &str, size: u64, modified: i64) -> Item {
    Item {
        name: name.into(),
        path: format!("/w/{name}"),
        size,
        modified,
    }
}

fn names(items: &[Item]) -> Vec<&str> {
    items.iter().map(|i| i.name.as_str()).collect()
}

#[test]
fn sorts_like_wallpapers_qml() {
    let items = vec![item("b10.png", 5, 1), item("B2.jpg", 9, 3), item("a.png", 1, 2)];
    assert_eq!(names(&sort(&items, "name", &[])), ["a.png", "B2.jpg", "b10.png"]);
    assert_eq!(
        names(&sort(&items, "name_rev", &[])),
        ["b10.png", "B2.jpg", "a.png"]
    );
    assert_eq!(names(&sort(&items, "time", &[])), ["B2.jpg", "a.png", "b10.png"]);
    assert_eq!(
        names(&sort(&items, "time_rev", &[])),
        ["b10.png", "a.png", "B2.jpg"]
    );
    assert_eq!(names(&sort(&items, "size", &[])), ["B2.jpg", "b10.png", "a.png"]);
    assert_eq!(
        names(&sort(&items, "size_rev", &[])),
        ["a.png", "b10.png", "B2.jpg"]
    );
    // custom: the saved ones in their order, the rest newest first
    let custom = vec!["a.png".to_owned(), "b10.png".to_owned()];
    assert_eq!(
        names(&sort(&items, "custom", &custom)),
        ["a.png", "b10.png", "B2.jpg"]
    );
    assert_eq!(
        names(&sort(&items, "custom", &[])),
        ["B2.jpg", "a.png", "b10.png"]
    );
    assert_eq!(effective_mode("", &custom), "custom");
    assert_eq!(effective_mode("", &[]), "");
    assert_eq!(effective_mode("time", &custom), "time");
}

#[test]
fn natural_order_counts_numbers() {
    assert_eq!(natural("img2", "img10"), Ordering::Less);
    assert_eq!(natural("Img2", "img2"), Ordering::Equal);
    assert_eq!(natural("a", "ab"), Ordering::Less);
}

#[test]
fn lists_pictures_only() {
    let dir = tempfile::tempdir().unwrap();
    for n in ["a.PNG", "b.jpeg", "c.txt", "d.svg"] {
        std::fs::write(dir.path().join(n), b"x").unwrap();
    }
    std::fs::create_dir(dir.path().join("sub.png")).unwrap();
    let mut got: Vec<String> = list(dir.path()).into_iter().map(|i| i.name).collect();
    got.sort();
    assert_eq!(got, ["a.PNG", "b.jpeg", "d.svg"]);
    assert!(list(&dir.path().join("missing")).is_empty());
}

#[test]
fn order_file_round_trip() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("cfg/wallpaper_order.json");
    assert!(load_order(&path).is_empty());
    let mut map = Map::new();
    map.insert("/w".into(), json!(["b.png", "a.png"]));
    save_order(&path, &map).unwrap();
    let back = load_order(&path);
    assert_eq!(order_for(&back, "/w/"), ["b.png", "a.png"]);
    let mut slash = Map::new();
    slash.insert("/w/".into(), json!(["x"]));
    assert_eq!(order_for(&slash, "/w"), ["x"]);
}

#[test]
fn moving_and_monitors() {
    let items = vec![item("a", 0, 0), item("b", 0, 0), item("c", 0, 0)];
    assert_eq!(names(&moved(&items, 2, 0).unwrap()), ["c", "a", "b"]);
    assert!(moved(&items, 0, 3).is_none());
    assert!(moved(&items, 1, 1).is_none());

    let entries = vec![json!({ "monitor": "DP-1", "path": "/a.png" })];
    assert_eq!(monitor_wallpaper(&entries, "DP-1"), "/a.png");
    assert_eq!(monitor_wallpaper(&entries, "HDMI-A-1"), "");
    let two = with_monitor(&entries, "HDMI-A-1", "/b.png");
    assert_eq!(two.len(), 2);
    let replaced = with_monitor(&two, "DP-1", "/c.png");
    assert_eq!(monitor_wallpaper(&replaced, "DP-1"), "/c.png");
    assert_eq!(with_monitor(&replaced, "DP-1", "").len(), 1);
}

#[test]
fn random_skips_the_current_one() {
    let items = vec![item("a", 0, 0), item("b", 0, 0)];
    for seed in 0..10 {
        assert_eq!(random(&items, "/w/a", seed).unwrap().name, "b");
    }
    let one = vec![item("a", 0, 0)];
    assert_eq!(random(&one, "/w/a", 3).unwrap().name, "a");
    assert!(random(&[], "", 1).is_none());
}

#[test]
fn reads_user_dirs() {
    let home = Path::new("/home/u");
    let text = "# comment\nXDG_DESKTOP_DIR=\"$HOME/Desktop\"\nXDG_PICTURES_DIR=\"$HOME/Bilder\"\n";
    assert_eq!(
        user_dir(text, "XDG_PICTURES_DIR", home).unwrap(),
        Path::new("/home/u/Bilder")
    );
    assert_eq!(
        user_dir("XDG_PICTURES_DIR=\"/data/pics\"", "XDG_PICTURES_DIR", home).unwrap(),
        Path::new("/data/pics")
    );
    assert!(user_dir(text, "XDG_MUSIC_DIR", home).is_none());
}
