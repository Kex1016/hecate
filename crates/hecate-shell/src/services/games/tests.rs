//! The library against a fake Steam tree built in a temp dir from `fixtures/`.

use std::path::{Path, PathBuf};
use std::time::Duration;

use super::art::{self, ArtKind};
use super::steam::{self, SteamSource};
use super::*;
use crate::services::hub::Handle;

const LIBRARYFOLDERS: &str = include_str!("fixtures/steam/steamapps/libraryfolders.vdf");
const LOCALCONFIG: &str = include_str!("fixtures/userdata/localconfig.vdf");

/// Shortcut app ids: Steam writes them as int32, so these are negative there.
const SHORTCUT: u32 = 0xdead_beef;
const SHORTCUT2: u32 = 0x8123_4567;

struct Fx {
    tmp: tempfile::TempDir,
    root: PathBuf,
    lib2: PathBuf,
    xdg: PathBuf,
}

impl Fx {
    fn user(&self) -> PathBuf {
        self.root.join("userdata/1000/config")
    }
    fn cache(&self) -> PathBuf {
        self.root.join("appcache/librarycache")
    }
    fn steam_source(&self) -> SteamSource {
        SteamSource::with_roots(vec![self.root.clone()])
    }
    fn sources(&self) -> Vec<Box<dyn GameSource>> {
        vec![
            Box::new(self.steam_source()),
            Box::new(desktop::DesktopSource {
                dirs: vec![self.xdg.clone()],
            }),
        ]
    }
}

fn put(path: &Path, text: impl AsRef<[u8]>) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, text).unwrap();
}

fn picture(path: &Path, w: u32, h: u32, rgb: [u8; 3]) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    ::image::RgbImage::from_pixel(w, h, ::image::Rgb(rgb))
        .save(path)
        .unwrap();
}

fn bin_str(out: &mut Vec<u8>, key: &str, val: &str) {
    out.push(0x01);
    out.extend_from_slice(key.as_bytes());
    out.push(0);
    out.extend_from_slice(val.as_bytes());
    out.push(0);
}

fn bin_int(out: &mut Vec<u8>, key: &str, val: i32) {
    out.push(0x02);
    out.extend_from_slice(key.as_bytes());
    out.push(0);
    out.extend_from_slice(&val.to_le_bytes());
}

/// A `shortcuts.vdf` with a played shortcut (tags, icon, quoted exe) and a never played one.
fn shortcuts_vdf() -> Vec<u8> {
    let mut b = vec![0x00];
    b.extend_from_slice(b"shortcuts\0");
    b.extend_from_slice(b"\x000\0");
    bin_int(&mut b, "appid", SHORTCUT as i32);
    bin_str(&mut b, "AppName", "Celeste Mod");
    bin_str(&mut b, "Exe", "\"/games/celeste/Celeste\"");
    bin_str(&mut b, "StartDir", "\"/games/celeste/\"");
    bin_str(&mut b, "icon", "/games/celeste/icon.png");
    bin_str(&mut b, "LaunchOptions", "--fast");
    bin_int(&mut b, "IsHidden", 0);
    bin_int(&mut b, "LastPlayTime", 1_750_000_000);
    b.extend_from_slice(b"\x00tags\0");
    bin_str(&mut b, "0", "fav");
    b.push(0x08);
    b.push(0x08);
    b.extend_from_slice(b"\x001\0");
    bin_int(&mut b, "appid", SHORTCUT2 as i32);
    bin_str(&mut b, "appname", "Zelda Fan Game");
    bin_str(&mut b, "exe", "/games/zelda");
    bin_int(&mut b, "lastplaytime", 0);
    b.push(0x08);
    b.push(0x08);
    b.push(0x08);
    b
}

fn fixture() -> Fx {
    let tmp = tempfile::tempdir().unwrap();
    let base = tmp.path().to_path_buf();
    let root = base.join("home/.local/share/Steam");
    let lib2 = base.join("games/SteamLibrary");
    let xdg = base.join("home/.local/share");
    let vdf = LIBRARYFOLDERS
        .replace("@LIB1@", &root.to_string_lossy())
        .replace("@LIB2@", &lib2.to_string_lossy());
    put(&root.join("steamapps/libraryfolders.vdf"), vdf);
    put(
        &root.join("steamapps/appmanifest_440.acf"),
        include_str!("fixtures/steam/steamapps/appmanifest_440.acf"),
    );
    put(
        &root.join("steamapps/appmanifest_1493710.acf"),
        include_str!("fixtures/steam/steamapps/appmanifest_1493710.acf"),
    );
    put(
        &root.join("steamapps/appmanifest_1000.acf"),
        include_str!("fixtures/steam/steamapps/appmanifest_1000.acf"),
    );
    put(
        &lib2.join("steamapps/appmanifest_730.acf"),
        include_str!("fixtures/lib2/steamapps/appmanifest_730.acf"),
    );
    put(
        &lib2.join("steamapps/appmanifest_620.acf"),
        include_str!("fixtures/lib2/steamapps/appmanifest_620.acf"),
    );
    // the anonymous user is ignored, user 2000 has played 440 less than user 1000
    std::fs::create_dir_all(root.join("userdata/0/config")).unwrap();
    put(&root.join("userdata/1000/config/localconfig.vdf"), LOCALCONFIG);
    put(&root.join("userdata/1000/config/shortcuts.vdf"), shortcuts_vdf());
    put(
        &root.join("userdata/2000/config/localconfig.vdf"),
        "\"UserLocalConfigStore\" { \"Software\" { \"Valve\" { \"Steam\" { \"Apps\" { \"440\" { \"LastPlayed\" \"1\" \"Playtime\" \"9999\" } } } } } }",
    );
    for (name, text) in [
        ("quake", include_str!("fixtures/applications/quake.desktop")),
        (
            "steam-440",
            include_str!("fixtures/applications/steam-440.desktop"),
        ),
        ("steam", include_str!("fixtures/applications/steam.desktop")),
        ("editor", include_str!("fixtures/applications/editor.desktop")),
        (
            "hidden-game",
            include_str!("fixtures/applications/hidden-game.desktop"),
        ),
    ] {
        put(&xdg.join(format!("applications/{name}.desktop")), text);
    }
    Fx { tmp, root, lib2, xdg }
}

// ---- Steam ----

#[test]
fn library_folders_lists_the_root_and_the_existing_extras() {
    let fx = fixture();
    let folders = steam::library_folders(&fx.root);
    assert_eq!(folders, vec![fx.root.clone(), fx.lib2.clone()]);
}

#[test]
fn roots_are_deduped_by_canonical_path() {
    let fx = fixture();
    let home = fx.tmp.path().join("home");
    // ~/.steam/steam is a symlink to the real root
    std::fs::create_dir_all(home.join(".steam")).unwrap();
    std::os::unix::fs::symlink(&fx.root, home.join(".steam/steam")).unwrap();
    let found = SteamSource::discover(&home);
    assert_eq!(found.roots, vec![fx.root.clone()]);
    assert!(
        SteamSource::discover(&fx.tmp.path().join("nobody"))
            .roots
            .is_empty()
    );
}

#[test]
fn manifests_skip_tools_and_unfinished_installs() {
    let fx = fixture();
    let first = steam::manifests(&fx.root.join("steamapps"));
    assert_eq!(first.iter().map(|m| m.appid).collect::<Vec<_>>(), vec![440]);
    let second = steam::manifests(&fx.lib2.join("steamapps"));
    // 620 is mid-download (flags 1026), 730 is installed with an update waiting (flags 6)
    assert_eq!(second.iter().map(|m| m.appid).collect::<Vec<_>>(), vec![730]);
    assert!(steam::is_tool(228980, "Steamworks Common Redistributables"));
    assert!(steam::is_tool(5, "Steam Linux Runtime 3.0 (sniper)"));
    assert!(!steam::is_tool(440, "Team Fortress 2"));
}

#[test]
fn steam_games_carry_stats_from_every_user() {
    let fx = fixture();
    let games = fx.steam_source().games();
    let by = |id: &str| {
        games
            .iter()
            .find(|g| g.id.id == id && g.id.source == Source::Steam)
            .unwrap()
    };
    assert_eq!(games.iter().filter(|g| g.id.source == Source::Steam).count(), 2);
    let tf2 = by("440");
    assert_eq!(tf2.title, "Team Fortress 2");
    // the newest last-played and the longest play time of the two users
    assert_eq!(tf2.last_played, Some(1_700_000_500));
    assert_eq!(tf2.playtime, Some(9999));
    assert_eq!(tf2.size_bytes, Some(26_000_000_000));
    assert_eq!(tf2.launch, Launch::Steam { appid: 440 });
    // lower-case keys in localconfig
    let cs = by("730");
    assert_eq!((cs.last_played, cs.playtime), (Some(1_650_000_000), Some(4500)));
    assert_eq!(cs.launch.argv(), ["hecate-steam", "--run", "730"]);
}

#[test]
fn shortcuts_come_from_binary_vdf() {
    let fx = fixture();
    let list = steam::shortcuts(&fx.user().join("shortcuts.vdf"));
    assert_eq!(list.len(), 2);
    assert_eq!(list[0].appid, SHORTCUT);
    assert_eq!(list[0].name, "Celeste Mod");
    assert_eq!(list[0].exe, "\"/games/celeste/Celeste\"");
    assert_eq!(list[0].launch_options, "--fast");
    assert_eq!(list[0].last_played, Some(1_750_000_000));
    assert_eq!(list[0].tags, vec!["fav"]);
    assert_eq!(list[1].name, "Zelda Fan Game");
    assert_eq!(list[1].last_played, Some(0));

    let games = fx.steam_source().games();
    let g = games
        .iter()
        .find(|g| g.id.source == Source::SteamShortcut && g.title == "Celeste Mod")
        .unwrap();
    let gameid = ((SHORTCUT as u64) << 32) | 0x0200_0000;
    assert_eq!(steam::shortcut_gameid(SHORTCUT), gameid);
    assert_eq!(g.id.id, SHORTCUT.to_string());
    assert_eq!(
        g.launch,
        Launch::SteamShortcut {
            appid: SHORTCUT,
            gameid
        }
    );
    assert_eq!(
        g.launch.argv(),
        ["hecate-steam".to_owned(), "--run".into(), gameid.to_string()]
    );
    assert_eq!(g.art.icon.as_deref(), Some("/games/celeste/icon.png"));
    let never = games.iter().find(|g| g.title == "Zelda Fan Game").unwrap();
    assert_eq!(never.last_played, None);
}

#[test]
fn broken_shortcuts_and_manifests_are_left_out() {
    assert!(steam::parse_shortcuts(b"not vdf at all").is_empty());
    assert!(steam::parse_shortcuts(&[]).is_empty());
    assert!(steam::manifest("garbage").is_none());
    assert!(steam::manifest("\"AppState\" { \"appid\" \"1\" }").is_none());
}

// ---- library ----

#[test]
fn desktop_source_keeps_games_and_drops_steams_own() {
    let fx = fixture();
    let games = desktop::DesktopSource {
        dirs: vec![fx.xdg.clone()],
    }
    .games();
    assert_eq!(games.len(), 1);
    let q = &games[0];
    assert_eq!(
        q.id,
        GameId {
            source: Source::Desktop,
            id: "quake.desktop".into()
        }
    );
    assert_eq!(q.title, "Quake");
    assert_eq!(
        q.launch,
        Launch::Desktop {
            id: "quake.desktop".into(),
            argv: vec!["quake".into(), "--fullscreen".into()]
        }
    );
    assert_eq!(q.launch.argv(), ["quake", "--fullscreen"]);
    assert_eq!(q.art.icon.as_deref(), Some("quake"));
}

#[test]
fn library_merges_and_sorts_by_last_played_then_title() {
    let fx = fixture();
    let lib = library(&fx.sources());
    let titles: Vec<&str> = lib.iter().map(|g| g.title.as_str()).collect();
    assert_eq!(
        titles,
        // played: shortcut (1.75e9), tf2 (1.7e9), cs2 (1.65e9); never played, by title
        // regardless of case: Quake, Zelda Fan Game
        [
            "Celeste Mod",
            "Team Fortress 2",
            "counter-Strike 2",
            "Quake",
            "Zelda Fan Game"
        ]
    );
    // twice the same source gives every game once
    let mut twice = fx.sources();
    twice.extend(fx.sources());
    assert_eq!(library(&twice).len(), lib.len());
    assert!(library(&[]).is_empty());
}

#[test]
fn never_played_titles_sort_case_insensitively() {
    struct Fixed(Vec<(&'static str, Option<u64>)>);
    impl GameSource for Fixed {
        fn name(&self) -> &'static str {
            "fixed"
        }
        fn games(&self) -> Vec<Game> {
            self.0
                .iter()
                .map(|(t, lp)| Game {
                    id: GameId {
                        source: Source::Desktop,
                        id: (*t).into(),
                    },
                    title: (*t).into(),
                    last_played: *lp,
                    playtime: None,
                    installed: true,
                    size_bytes: None,
                    launch: Launch::Desktop {
                        id: (*t).into(),
                        argv: vec![],
                    },
                    art: ArtFiles::default(),
                })
                .collect()
        }
    }
    let src: Vec<Box<dyn GameSource>> = vec![Box::new(Fixed(vec![
        ("b", None),
        ("A", None),
        ("c", Some(1)),
        ("a2", None),
    ]))];
    let titles: Vec<String> = library(&src).into_iter().map(|g| g.title).collect();
    assert_eq!(titles, ["c", "A", "a2", "b"]);
}

// ---- art paths ----

#[test]
fn art_paths_new_layout_old_layout_and_grid_override() {
    let fx = fixture();
    let cache = fx.cache();
    let grid = fx.user().join("grid");
    let grids = vec![grid.clone()];
    let jpg = |p: PathBuf| picture(&p, 4, 6, [1, 2, 3]);

    // 440: the 2024 layout (cover and header in the app dir), a custom cover that wins
    jpg(cache.join("440/library_600x900.jpg"));
    jpg(cache.join("440/header.jpg"));
    jpg(cache.join("440/logo.png"));
    jpg(grid.join("440p.png"));
    // 441: the files sit in a hashed subfolder
    jpg(cache.join("441/0123456789abcdef/library_600x900.jpg"));
    jpg(cache.join("441/0123456789abcdef/library_hero.jpg"));
    // 442: the flat layout from before 2024
    jpg(cache.join("442_library_600x900.jpg"));
    jpg(cache.join("442_library_hero.jpg"));
    jpg(cache.join("442_logo.png"));
    jpg(cache.join("442_header.jpg"));
    // 443: a custom hero, logo and wide header over Steam's own
    jpg(cache.join("443/library_hero.jpg"));
    jpg(grid.join("443_hero.jpg"));
    jpg(grid.join("443_logo.png"));
    jpg(grid.join("443.png"));

    let a = steam::art_files(&cache, &grids, 440);
    assert_eq!(a.cover, Some(grid.join("440p.png")));
    assert_eq!(a.header, Some(cache.join("440/header.jpg")));
    assert_eq!(a.logo, Some(cache.join("440/logo.png")));
    assert_eq!(a.hero, None);

    let a = steam::art_files(&cache, &grids, 441);
    assert_eq!(
        a.cover,
        Some(cache.join("441/0123456789abcdef/library_600x900.jpg"))
    );
    assert_eq!(a.hero, Some(cache.join("441/0123456789abcdef/library_hero.jpg")));

    let a = steam::art_files(&cache, &grids, 442);
    assert_eq!(a.cover, Some(cache.join("442_library_600x900.jpg")));
    assert_eq!(a.hero, Some(cache.join("442_library_hero.jpg")));
    assert_eq!(a.logo, Some(cache.join("442_logo.png")));
    assert_eq!(a.header, Some(cache.join("442_header.jpg")));

    let a = steam::art_files(&cache, &grids, 443);
    assert_eq!(a.hero, Some(grid.join("443_hero.jpg")));
    assert_eq!(a.logo, Some(grid.join("443_logo.png")));
    assert_eq!(a.header, Some(grid.join("443.png")));
    assert_eq!(a.cover, None);

    assert_eq!(steam::art_files(&cache, &grids, 999), ArtFiles::default());
}

#[test]
fn shortcut_games_get_their_grid_art_by_the_shortcut_appid() {
    let fx = fixture();
    picture(&fx.user().join(format!("grid/{SHORTCUT}p.png")), 4, 6, [9, 9, 9]);
    picture(
        &fx.cache().join(format!("{SHORTCUT2}_header.jpg")),
        4,
        2,
        [9, 9, 9],
    );
    let games = fx.steam_source().games();
    let g = games.iter().find(|g| g.title == "Celeste Mod").unwrap();
    assert_eq!(g.art.cover, Some(fx.user().join(format!("grid/{SHORTCUT}p.png"))));
    let z = games.iter().find(|g| g.title == "Zelda Fan Game").unwrap();
    assert_eq!(
        z.art.header,
        Some(fx.cache().join(format!("{SHORTCUT2}_header.jpg")))
    );
}

// ---- art loading and its cache ----

fn game_with(art: ArtFiles) -> Game {
    Game {
        id: GameId {
            source: Source::Steam,
            id: "7".into(),
        },
        title: "Seven".into(),
        last_played: None,
        playtime: None,
        installed: true,
        size_bytes: None,
        launch: Launch::Steam { appid: 7 },
        art,
    }
}

fn pixels(a: &art::Art) -> (u32, u32, Vec<u8>) {
    match &a.original {
        iced::widget::image::Handle::Rgba {
            width,
            height,
            pixels,
            ..
        } => (*width, *height, pixels.to_vec()),
        other => panic!("not rgba: {other:?}"),
    }
}

fn px(a: &art::Art, x: u32, y: u32) -> [u8; 3] {
    let (w, _, p) = pixels(a);
    let i = ((y * w + x) * 4) as usize;
    [p[i], p[i + 1], p[i + 2]]
}

fn pngs(dir: &Path) -> Vec<PathBuf> {
    let mut v: Vec<PathBuf> = std::fs::read_dir(dir)
        .map(|rd| rd.flatten().map(|e| e.path()).collect())
        .unwrap_or_default();
    v.sort();
    v
}

#[test]
fn cover_scales_to_cover_the_tile_and_caches_two_pngs() {
    let tmp = tempfile::tempdir().unwrap();
    let cache = tmp.path().join("cache");
    let cover = tmp.path().join("cover.jpg");
    // a wide picture: red left half, blue right half, so a centre crop keeps both
    let mut im = ::image::RgbImage::new(200, 100);
    for (x, _, p) in im.enumerate_pixels_mut() {
        *p = if x < 100 {
            ::image::Rgb([200, 0, 0])
        } else {
            ::image::Rgb([0, 0, 200])
        };
    }
    im.save(&cover).unwrap();
    let game = game_with(ArtFiles {
        cover: Some(cover.clone()),
        ..Default::default()
    });

    let a = art::load_blocking(&cache, &game, ArtKind::Cover, 96, 144, &[]).unwrap();
    assert_eq!((a.width, a.height), (96, 144));
    let (w, h, p) = pixels(&a);
    assert_eq!((w, h, p.len()), (96, 144, 96 * 144 * 4));
    assert!(px(&a, 5, 70)[0] > 150, "left is red");
    assert!(px(&a, 90, 70)[2] > 150, "right is blue");
    // two files: the original and the dithered copy
    let files = pngs(&cache);
    assert_eq!(files.len(), 2, "{files:?}");
    assert!(files.iter().any(|f| f.to_string_lossy().ends_with(".dither.png")));

    // the dithered copy is whole 1x1 cells here (96 / 96) and only palette colours
    let pal: Vec<[u8; 3]> = haiiro_iced::tokens::palette::ALL
        .iter()
        .map(|(_, h)| [(h >> 16) as u8, (h >> 8) as u8, *h as u8])
        .collect();
    let d = ::image::open(
        files
            .iter()
            .find(|f| f.to_string_lossy().ends_with(".dither.png"))
            .unwrap(),
    )
    .unwrap()
    .to_rgba8();
    assert_eq!(d.dimensions(), (96, 144));
    assert!(d.pixels().all(|p| pal.contains(&[p[0], p[1], p[2]])));
}

#[test]
fn a_second_load_reads_the_cache_and_a_new_mtime_misses() {
    let tmp = tempfile::tempdir().unwrap();
    let cache = tmp.path().join("cache");
    let cover = tmp.path().join("cover.png");
    picture(&cover, 40, 60, [200, 0, 0]);
    let game = game_with(ArtFiles {
        cover: Some(cover.clone()),
        ..Default::default()
    });

    let first = art::load_blocking(&cache, &game, ArtKind::Cover, 20, 30, &[]).unwrap();
    assert!(px(&first, 10, 15)[0] > 150);
    let files = pngs(&cache);
    assert_eq!(files.len(), 2);

    // replace the cached original with a green one: only a disk hit can show it
    let original = files
        .iter()
        .find(|f| !f.to_string_lossy().ends_with(".dither.png"))
        .unwrap();
    ::image::RgbaImage::from_pixel(20, 30, ::image::Rgba([0, 200, 0, 255]))
        .save(original)
        .unwrap();
    let hit = art::load_blocking(&cache, &game, ArtKind::Cover, 20, 30, &[]).unwrap();
    assert_eq!(px(&hit, 10, 15), [0, 200, 0]);
    assert_eq!(pngs(&cache).len(), 2);

    // another size is another entry
    art::load_blocking(&cache, &game, ArtKind::Cover, 24, 36, &[]).unwrap();
    assert_eq!(pngs(&cache).len(), 4);

    // the file changes (new picture, later mtime): a miss, drawn fresh
    picture(&cover, 40, 60, [0, 0, 200]);
    let f = std::fs::File::options().write(true).open(&cover).unwrap();
    f.set_modified(std::time::SystemTime::now() + Duration::from_secs(3600))
        .unwrap();
    let fresh = art::load_blocking(&cache, &game, ArtKind::Cover, 20, 30, &[]).unwrap();
    assert!(px(&fresh, 10, 15)[2] > 150);
    assert_eq!(pngs(&cache).len(), 6);
}

#[test]
fn a_cache_entry_of_the_wrong_size_is_ignored() {
    let tmp = tempfile::tempdir().unwrap();
    let cache = tmp.path().join("cache");
    let cover = tmp.path().join("cover.png");
    picture(&cover, 40, 60, [200, 0, 0]);
    let game = game_with(ArtFiles {
        cover: Some(cover),
        ..Default::default()
    });
    art::load_blocking(&cache, &game, ArtKind::Cover, 20, 30, &[]).unwrap();
    for f in pngs(&cache) {
        ::image::RgbaImage::from_pixel(3, 3, ::image::Rgba([0, 200, 0, 255]))
            .save(f)
            .unwrap();
    }
    let a = art::load_blocking(&cache, &game, ArtKind::Cover, 20, 30, &[]).unwrap();
    assert_eq!((a.width, a.height), (20, 30));
    assert!(px(&a, 10, 15)[0] > 150);
}

#[test]
fn cover_falls_back_to_the_header_then_a_generated_tile() {
    let tmp = tempfile::tempdir().unwrap();
    let header = tmp.path().join("header.jpg");
    picture(&header, 460, 215, [250, 250, 250]);
    let junk = tmp.path().join("cover.jpg");
    std::fs::write(&junk, b"this is not a picture").unwrap();

    // a cover that won't decode is as good as none: the header, centred on a background
    let game = game_with(ArtFiles {
        cover: Some(junk.clone()),
        header: Some(header),
        ..Default::default()
    });
    let a = art::load_blocking(&tmp.path().join("c1"), &game, ArtKind::Cover, 92, 138, &[]).unwrap();
    assert_eq!((a.width, a.height), (92, 138));
    assert!(px(&a, 46, 69)[0] > 200, "the header is in the middle");
    assert_eq!(
        px(&a, 0, 0),
        [0x19, 0x17, 0x24],
        "the background is base in the corner"
    );

    // nothing usable: the generated tile, the same as asking for it directly
    let game = game_with(ArtFiles {
        cover: Some(junk.clone()),
        ..Default::default()
    });
    let a = art::load_blocking(&tmp.path().join("c2"), &game, ArtKind::Cover, 92, 138, &[]).unwrap();
    let tile = art::generated_tile(&game.id, 92, 138);
    assert_eq!(pixels(&a).2, tile.into_raw());
    let none = game_with(ArtFiles::default());
    assert!(art::load_blocking(&tmp.path().join("c3"), &none, ArtKind::Cover, 92, 138, &[]).is_some());
}

#[test]
fn cover_falls_back_to_the_desktop_icon() {
    let tmp = tempfile::tempdir().unwrap();
    let data = tmp.path().join("data");
    picture(
        &data.join("icons/hicolor/256x256/apps/quake.png"),
        256,
        256,
        [250, 250, 250],
    );
    let game = game_with(ArtFiles {
        icon: Some("quake".into()),
        ..Default::default()
    });
    let a = art::load_blocking(&tmp.path().join("c"), &game, ArtKind::Cover, 92, 138, &[data]).unwrap();
    assert!(px(&a, 46, 69)[0] > 200);
    assert_eq!(px(&a, 2, 2), [0x19, 0x17, 0x24]);
}

#[test]
fn hero_is_the_file_or_nothing() {
    let tmp = tempfile::tempdir().unwrap();
    let cache = tmp.path().join("cache");
    let hero = tmp.path().join("hero.jpg");
    picture(&hero, 192, 62, [10, 200, 10]);
    let with = game_with(ArtFiles {
        hero: Some(hero),
        header: Some(tmp.path().join("nope.jpg")),
        ..Default::default()
    });
    let a = art::load_blocking(&cache, &with, ArtKind::Hero, 96, 31, &[]).unwrap();
    assert_eq!((a.width, a.height), (96, 31));
    assert!(px(&a, 48, 15)[1] > 150);
    assert!(
        art::load_blocking(
            &cache,
            &game_with(ArtFiles::default()),
            ArtKind::Hero,
            96,
            31,
            &[]
        )
        .is_none()
    );
    let junk = tmp.path().join("junk.jpg");
    std::fs::write(&junk, [0u8; 64]).unwrap();
    let bad = game_with(ArtFiles {
        hero: Some(junk),
        ..Default::default()
    });
    assert!(art::load_blocking(&cache, &bad, ArtKind::Hero, 96, 31, &[]).is_none());
    // zero-sized tiles never panic
    assert!(art::load_blocking(&cache, &with, ArtKind::Hero, 0, 31, &[]).is_none());
}

// ---- the service ----

#[test]
fn watcher_events_are_the_games_files() {
    for p in [
        "/s/steamapps/appmanifest_440.acf",
        "/s/steamapps/libraryfolders.vdf",
        "/s/userdata/1/config/localconfig.vdf",
        "/s/userdata/1/config/shortcuts.vdf",
        "/s/userdata/1/config/grid/440p.png",
        "/d/applications/quake.desktop",
    ] {
        assert!(relevant(Path::new(p)), "{p}");
    }
    for p in [
        "/s/steamapps/downloading",
        "/s/userdata/1/config/other.vdf",
        "/d/applications/mimeinfo.cache",
    ] {
        assert!(!relevant(Path::new(p)), "{p}");
    }
}

#[test]
fn the_service_loads_then_follows_the_files() {
    let fx = fixture();
    *TEST_SOURCES.lock().unwrap() = Some((fx.root.clone(), fx.xdg.clone()));
    let rt = crate::services::hub::runtime();
    rt.block_on(async {
        let h = Handle::<Games>::get();
        let s = h
            .wait_for(Duration::from_secs(20), |s| s.loaded)
            .await
            .expect("loads");
        assert_eq!(s.games.len(), 5);

        // a game installs: its manifest appears
        put(
            &fx.root.join("steamapps/appmanifest_5000.acf"),
            "\"AppState\" { \"appid\" \"5000\" \"name\" \"Fresh Install\" \"StateFlags\" \"4\" }",
        );
        let s = h
            .wait_for(Duration::from_secs(20), |s| {
                s.games.iter().any(|g| g.title == "Fresh Install")
            })
            .await
            .expect("manifest noticed");
        assert_eq!(s.games.len(), 6);

        // a desktop entry appears
        put(
            &fx.xdg.join("applications/doom.desktop"),
            "[Desktop Entry]\nType=Application\nName=Doom\nExec=doom\nCategories=Game;\n",
        );
        h.wait_for(Duration::from_secs(20), |s| {
            s.games.iter().any(|g| g.title == "Doom")
        })
        .await
        .expect("entry noticed");

        // and by hand
        std::fs::remove_file(fx.xdg.join("applications/doom.desktop")).unwrap();
        h.send(Command::Refresh);
        h.wait_for(Duration::from_secs(20), |s| {
            !s.games.iter().any(|g| g.title == "Doom")
        })
        .await
        .expect("refresh");
    });
    *TEST_SOURCES.lock().unwrap() = None;
}
