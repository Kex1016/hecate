use haiiro_iced::iced::keyboard::Key;
use haiiro_iced::iced::keyboard::key::{Code, Named, Physical};
use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

use hecate_ipc::Window;

use super::launch::{self, Launches, Owner, Phase, TileState};
use super::model::{self, Dir, Filter, Model, Page, Sort};
use super::*;
use crate::config::Config;
use crate::core::surfaces::SurfaceKey;
use crate::services::gamepad;
use crate::services::games::{ArtFiles, Game, GameId, Launch, Source};

const NOW: u64 = 1_800_000_000;

fn game(source: Source, id: &str, title: &str, last: Option<u64>, play: Option<u64>) -> Game {
    let launch = match source {
        Source::Steam => Launch::Steam {
            appid: id.parse().unwrap(),
        },
        Source::SteamShortcut => Launch::SteamShortcut {
            appid: id.parse().unwrap(),
            gameid: (id.parse::<u64>().unwrap() << 32) | 0x0200_0000,
        },
        Source::Desktop => Launch::Desktop {
            id: format!("{id}.desktop"),
            argv: vec![id.into()],
        },
    };
    Game {
        id: GameId {
            source,
            id: id.into(),
        },
        title: title.into(),
        last_played: last,
        playtime: play,
        installed: true,
        size_bytes: Some(1_200_000_000),
        launch,
        art: ArtFiles::default(),
    }
}

/// The board's six placeholder games plus a few more, in library order (last played first).
fn library() -> Vec<Game> {
    let h = 3600;
    let d = 86_400;
    vec![
        game(
            Source::Steam,
            "2410100",
            "Lantern Moth",
            Some(NOW - 2 * h),
            Some(41 * 60),
        ),
        game(
            Source::Steam,
            "2410200",
            "Saltwind",
            Some(NOW - 30 * h),
            Some(12 * 60),
        ),
        game(
            Source::Steam,
            "2410500",
            "Orbit Café",
            Some(NOW - 3 * d),
            Some(6 * 60),
        ),
        game(
            Source::Steam,
            "2410300",
            "Deepwell",
            Some(NOW - 5 * d),
            Some(88 * 60),
        ),
        game(
            Source::Steam,
            "2410400",
            "Tin Knight",
            Some(NOW - 8 * d),
            Some(3 * 60),
        ),
        game(
            Source::SteamShortcut,
            "3000000001",
            "Night Bus",
            Some(NOW - 40 * d),
            Some(19 * 60),
        ),
        game(
            Source::Desktop,
            "org.example.Patience",
            "Patience",
            Some(NOW - 50 * d),
            None,
        ),
        game(Source::Desktop, "supertux2", "SuperTux", None, None),
        game(Source::Steam, "2410600", "Ash Garden", None, None),
    ]
}

fn window(id: u64, app_id: &str, pid: i32, focused: bool) -> Window {
    serde_json::from_value(serde_json::json!({
        "id": id, "title": app_id, "app_id": app_id, "pid": pid, "workspace_id": 1,
        "is_focused": focused, "is_floating": false, "is_urgent": false,
        "layout": {
            "window_size": [800, 600], "tile_size": [800.0, 600.0],
            "pos_in_scrolling_layout": null, "tile_pos_in_workspace_view": null,
            "window_offset_in_tile": [0.0, 0.0]
        },
        "output": "DP-1", "geometry": { "x": 0, "y": 0, "width": 800, "height": 600 },
        "stacking": 0, "is_maximized": false, "is_fullscreen": true, "is_minimized": false,
        "always_on_top": false, "always_on_bottom": false, "omnipresent": false, "is_x11": true
    }))
    .unwrap()
}

/// A process tree for the tests: pid -> parent.
fn tree(pairs: &[(i32, i32)]) -> impl Fn(i32) -> Option<i32> {
    let map: HashMap<i32, i32> = pairs.iter().copied().collect();
    move |p| map.get(&p).copied()
}

fn ctx() -> Ctx {
    Ctx::new(Arc::new(Config::default()))
}

#[test]
fn continue_row_is_six_most_recent() {
    let g = library();
    let row = model::continue_row(&g);
    let titles: Vec<&str> = row.iter().map(|&i| g[i].title.as_str()).collect();
    assert_eq!(
        titles,
        [
            "Lantern Moth",
            "Saltwind",
            "Orbit Café",
            "Deepwell",
            "Tin Knight",
            "Night Bus"
        ]
    );
}

#[test]
fn continue_row_fills_up_with_unplayed() {
    let mut g = library();
    g.truncate(2);
    g.push(game(Source::Desktop, "a", "Alpha", None, None));
    let mut gone = game(Source::Steam, "9", "Uninstalled", Some(NOW), None);
    gone.installed = false;
    g.push(gone);
    let row = model::continue_row(&g);
    assert_eq!(row, vec![0, 1, 2]);
}

#[test]
fn games_page_filters_and_sorts() {
    let g = library();
    let titles = |f, s| -> Vec<String> {
        model::games_page(&g, f, s)
            .iter()
            .map(|&i| g[i].title.clone())
            .collect()
    };
    let all = titles(Filter::All, Sort::LastPlayed);
    assert_eq!(all.len(), 9);
    assert_eq!(all[0], "Lantern Moth");
    // never played last, by title
    assert_eq!(&all[7..], ["Ash Garden", "SuperTux"]);
    assert_eq!(titles(Filter::Desktop, Sort::Title), ["Patience", "SuperTux"]);
    let steam = titles(Filter::Steam, Sort::PlayTime);
    assert_eq!(steam[0], "Deepwell");
    assert!(steam.contains(&"Night Bus".to_owned()));
    assert!(!steam.contains(&"Patience".to_owned()));
    assert_eq!(titles(Filter::All, Sort::Title)[0], "Ash Garden");
}

#[test]
fn grid_moves_stop_at_edges() {
    use model::grid_move;
    // 9 tiles, rows of 6: row 0 = 0..6, row 1 = 6..9
    assert_eq!(grid_move(0, 9, 6, Dir::Left), 0);
    assert_eq!(grid_move(5, 9, 6, Dir::Right), 5);
    assert_eq!(grid_move(4, 9, 6, Dir::Down), 8, "onto the short last row's end");
    assert_eq!(grid_move(2, 9, 6, Dir::Down), 8);
    assert_eq!(grid_move(1, 9, 6, Dir::Down), 7);
    assert_eq!(grid_move(7, 9, 6, Dir::Up), 1);
    assert_eq!(grid_move(8, 9, 6, Dir::Right), 8);
    assert_eq!(grid_move(0, 0, 6, Dir::Right), 0);
}

#[test]
fn games_page_scrolls_a_row_at_a_time() {
    assert_eq!(model::scroll_to(0, 7, 6, 2), 0);
    assert_eq!(model::scroll_to(0, 12, 6, 2), 1);
    assert_eq!(model::scroll_to(3, 7, 6, 2), 1);
    let mut g = library();
    for n in 0..20 {
        g.push(game(
            Source::Steam,
            &format!("5{n:03}"),
            &format!("Extra {n:02}"),
            None,
            None,
        ));
    }
    let mut m = Model {
        page: Page::Games,
        ..Model::default()
    };
    for _ in 0..3 {
        m.move_focus(&g, Dir::Down);
    }
    assert_eq!(m.games_focus, 18);
    assert_eq!(m.games_top, 2);
    // art for the visible rows (2, 3) plus one each way (1, 4)
    assert_eq!(m.art_window(&g).len(), 3 * 6 + 5);
    m.move_focus(&g, Dir::Up);
    m.move_focus(&g, Dir::Up);
    assert_eq!(m.games_top, 1);
}

#[test]
fn pages_wrap_and_sort_keeps_the_game() {
    let g = library();
    let mut m = Model::default();
    m.tab(-1);
    assert_eq!(m.page, Page::Media);
    m.tab(1);
    m.tab(1);
    assert_eq!(m.page, Page::Games);
    m.move_focus(&g, Dir::Right);
    m.move_focus(&g, Dir::Right);
    let before = m.focused(&g).unwrap().title.clone();
    m.cycle_sort(&g);
    assert_eq!(m.sort, Sort::Title);
    assert_eq!(m.focused(&g).unwrap().title, before);
    m.cycle_filter();
    assert_eq!(m.filter, Filter::Steam);
    assert_eq!(m.games_focus, 0);
}

#[test]
fn library_change_keeps_focus_on_the_game() {
    let mut g = library();
    let mut m = Model::default();
    m.move_focus(&g, Dir::Right);
    m.move_focus(&g, Dir::Right);
    let id = m.focused(&g).unwrap().id.clone();
    assert_eq!(g[2].id, id);
    // Saltwind was just played: it moves to the front, Orbit Café keeps the focus
    g[1].last_played = Some(NOW);
    g.swap(0, 1);
    m.library_changed(Some(id.clone()), &g);
    assert_eq!(m.focused(&g).unwrap().id, id);
    m.library_changed(Some(id), &[]);
    assert!(m.focused(&[]).is_none());
}

#[test]
fn words_under_tiles() {
    assert_eq!(model::ago(Some(NOW - 2 * 3600), NOW), "2h ago");
    assert_eq!(model::ago(Some(NOW - 30 * 3600), NOW), "yesterday");
    assert_eq!(model::ago(Some(NOW - 3 * 86_400), NOW), "3 days ago");
    assert_eq!(model::ago(Some(NOW - 8 * 86_400), NOW), "last week");
    assert_eq!(model::ago(Some(NOW - 40 * 86_400), NOW), "last month");
    assert_eq!(model::ago(None, NOW), "never played");
    assert_eq!(model::ago(Some(NOW - 10), NOW), "just now");
    assert_eq!(model::playtime(Some(41 * 60)).as_deref(), Some("41 h"));
    assert_eq!(model::playtime(Some(25)).as_deref(), Some("25 min"));
    assert_eq!(model::playtime(Some(0)), None);
    assert_eq!(model::size(Some(1_200_000_000)).as_deref(), Some("1.2 GB"));
    assert_eq!(model::size(Some(640_000_000)).as_deref(), Some("640 MB"));
}

#[test]
fn launch_commands() {
    let g = library();
    assert_eq!(launch::argv(&g[0]), ["hecate-steam", "--run", "2410100"]);
    assert_eq!(launch::argv(&g[5])[..2], ["hecate-steam", "--run"]);
    assert_eq!(launch::argv(&g[7]), ["supertux2"]);
}

#[test]
fn steam_game_starts_when_it_holds_the_pad() {
    let g = library();
    let parent = tree(&[]);
    let t0 = Instant::now();
    let mut l = Launches::default();
    // Steam's gamescope window is already up from before: no new window comes
    let kitty = window(1, "kitty", 100, false);
    let wins = vec![kitty.clone(), window(2, "gamescope", 200, true)];
    l.start(&g[1], &wins, None, t0);
    assert_eq!(l.state(&g[1], &wins, &parent), TileState::Starting);
    let started = l.settle(
        &g,
        &wins,
        &Owner::Free,
        Some(2),
        t0 + Duration::from_secs(2),
        &parent,
    );
    assert!(started.is_empty());
    // Proton's winedevice.exe holds the pad with the game's app id
    let owner = Owner::Game {
        pid: 300,
        app_id: Some("2410200".into()),
        window: Some(2),
    };
    let started = l.settle(&g, &wins, &owner, Some(2), t0 + Duration::from_secs(9), &parent);
    assert_eq!(started, vec![g[1].id.clone()]);
    // it resumes into the gamescope window while that is open
    assert_eq!(l.state(&g[1], &wins, &parent), TileState::Running(2));
    let before = vec![kitty];
    let _ = l.settle(
        &g,
        &before,
        &Owner::Free,
        Some(1),
        t0 + Duration::from_secs(60),
        &parent,
    );
    assert_eq!(l.state(&g[1], &before, &parent), TileState::Idle);
}

#[test]
fn any_new_window_during_a_launch_counts() {
    // hecate-steam -> systemd-run -> gamescope: not our process tree, not steam_app_<id>
    let g = library();
    let parent = tree(&[]);
    let t0 = Instant::now();
    let mut l = Launches::default();
    let before = vec![window(1, "kitty", 100, true)];
    l.start(&g[1], &before, None, t0);
    let mut wins = before.clone();
    wins.push(window(2, "gamescope", 200, false));
    let started = l.settle(&g, &wins, &Owner::Free, Some(1), t0, &parent);
    assert_eq!(started, vec![g[1].id.clone()]);
    assert_eq!(l.state(&g[1], &wins, &parent), TileState::Running(2));
    // Steam's client window steps the home aside too, but resume doesn't land there
    l.start(&g[2], &wins, None, t0);
    let mut more = wins.clone();
    more.push(window(3, "steam", 300, false));
    let started = l.settle(&g, &more, &Owner::Free, Some(1), t0, &parent);
    assert_eq!(started, vec![g[2].id.clone()]);
    assert_eq!(l.state(&g[2], &more, &parent), TileState::Idle);
}

#[test]
fn a_new_window_closes_the_open_home() {
    let mut ctx = ctx();
    let mut h = home_with(library());
    ctx.compositor.windows = vec![window(1, "kitty", 100, true)];
    let ev = Event::Compositor(Arc::new(hecate_ipc::Event::WindowsChanged { windows: vec![] }));
    let _ = h.event(&ev, &ctx);
    assert!(h.open);
    ctx.compositor.windows.push(window(2, "foot", 200, false));
    let _ = h.event(&ev, &ctx);
    assert!(!h.open);
    let crate::core::surfaces::Kind::Layer(spec) = &h.surfaces(&ctx)[0].kind else {
        panic!("not a layer");
    };
    assert_eq!(spec.keyboard, KeyboardInteractivity::None);
}

#[test]
fn desktop_game_starts_with_a_window_of_its_process() {
    let g = library();
    // launched pid 500 -> wrapper -> 502, whose window has an unrelated app id
    let parent = tree(&[(501, 500), (502, 501)]);
    let t0 = Instant::now();
    let mut l = Launches::default();
    l.start(&g[7], &[], Some(500), t0);
    let wins = vec![window(9, "SDL_App", 502, true)];
    let started = l.settle(&g, &wins, &Owner::Free, Some(9), t0, &parent);
    assert_eq!(started, vec![g[7].id.clone()]);
    assert_eq!(l.state(&g[7], &wins, &parent), TileState::Running(9));
}

#[test]
fn desktop_game_matched_by_app_id() {
    let g = library();
    let parent = tree(&[]);
    let w = window(3, "org.example.Patience", 77, false);
    assert!(launch::is_games_window(&g[6], &w, None, &parent));
    let w = window(3, "patience", 77, false);
    assert!(launch::is_games_window(&g[6], &w, None, &parent));
    let w = window(3, "kitty", 77, false);
    assert!(!launch::is_games_window(&g[6], &w, None, &parent));
}

#[test]
fn a_game_running_in_desktop_steam_resumes() {
    let g = library();
    let parent = tree(&[]);
    let l = Launches::default();
    let wins = vec![window(4, "steam_app_2410300", 40, false)];
    assert_eq!(l.state(&g[3], &wins, &parent), TileState::Running(4));
    assert_eq!(TileState::Running(4).action(), "resume");
}

#[test]
fn a_launch_that_never_shows_fails_then_clears() {
    let g = library();
    let parent = tree(&[]);
    let t0 = Instant::now();
    let mut l = Launches::default();
    l.start(&g[0], &[], None, t0);
    let _ = l.settle(
        &g,
        &[],
        &Owner::Free,
        None,
        t0 + launch::TIMEOUT - Duration::from_secs(1),
        &parent,
    );
    assert!(matches!(l.phase(&g[0].id), Some(Phase::Starting { .. })));
    let _ = l.settle(&g, &[], &Owner::Free, None, t0 + launch::TIMEOUT, &parent);
    assert!(matches!(l.phase(&g[0].id), Some(Phase::Failed { .. })));
    assert_eq!(l.state(&g[0], &[], &parent), TileState::Failed);
    assert_eq!(TileState::Failed.action(), "play");
    let _ = l.settle(
        &g,
        &[],
        &Owner::Free,
        None,
        t0 + launch::TIMEOUT + launch::FAILED_FOR,
        &parent,
    );
    assert!(!l.any());
}

#[test]
fn an_old_window_doesnt_count_as_the_launch() {
    let g = library();
    let parent = tree(&[]);
    let t0 = Instant::now();
    let mut l = Launches::default();
    // already running in desktop Steam: the window was there before
    let wins = vec![window(4, "steam_app_2410100", 40, false)];
    l.start(&g[0], &wins, None, t0);
    let started = l.settle(&g, &wins, &Owner::Free, None, t0, &parent);
    assert!(started.is_empty());
}

#[test]
fn descends_walks_the_tree() {
    let parent = tree(&[(3, 2), (2, 1)]);
    assert!(launch::descends(3, 3, &parent));
    assert!(launch::descends(3, 2, &parent));
    assert!(!launch::descends(2, 3, &parent));
    assert!(launch::proc_parent(std::process::id() as i32).is_some());
}

fn home_with(games: Vec<Game>) -> PadHome {
    let mut h = PadHome {
        library: Arc::new(games::State { loaded: true, games }),
        ..PadHome::default()
    };
    h.open = true;
    h.mapped = true;
    h
}

#[test]
fn panel_pages_and_details() {
    let ctx = ctx();
    let mut h = home_with(library());
    assert!(!h.surfaces(&ctx).is_empty());
    let _ = h.nav(Nav::Move(Dir::Right), &ctx);
    assert_eq!(h.model.focused(&h.library.games).unwrap().title, "Saltwind");
    let _ = h.nav(Nav::Y, &ctx);
    assert!(h.model.details);
    // moving is off while the details window is up; B closes it, B again closes the home
    let _ = h.nav(Nav::Move(Dir::Right), &ctx);
    assert_eq!(h.model.home_focus, 1);
    let _ = h.nav(Nav::B, &ctx);
    assert!(!h.model.details && h.open);
    let _ = h.nav(Nav::Tab(1), &ctx);
    assert_eq!(h.model.page, Page::Games);
    let _ = h.nav(Nav::Menu, &ctx);
    assert_eq!(h.model.filter, Filter::Steam);
    let _ = h.nav(Nav::B, &ctx);
    assert!(!h.open);
}

#[test]
fn pad_mode_opens_and_closes_the_home() {
    let ctx = ctx();
    let mut h = PadHome::default();
    let state = |mode| gamepad::State {
        mode,
        ..gamepad::State::default()
    };
    let _ = h.gamepad(&state(Mode::Pad), &ctx);
    assert!(h.open);
    // closed by hand, it stays closed while gamepad mode goes on
    let _ = h.nav(Nav::B, &ctx);
    let _ = h.gamepad(&state(Mode::Pad), &ctx);
    assert!(!h.open);
    let _ = h.shortcut("padHomeOpen", true, &ctx);
    let _ = h.gamepad(&state(Mode::Game), &ctx);
    assert!(!h.open);
    let _ = h.update(Message::Closed, &ctx);
    assert!(h.surfaces(&ctx).is_empty());
    let _ = h.shortcut("padHome", true, &ctx);
    assert!(h.open);
}

#[test]
fn the_home_stays_shut_under_the_lock() {
    // N18 #2: pad mode under the lock opens nothing, and its shortcuts only close the home
    let mut ctx = ctx();
    ctx.locking = true;
    let mut h = PadHome::default();
    let state = |mode| gamepad::State {
        mode,
        ..gamepad::State::default()
    };
    let _ = h.gamepad(&state(Mode::Pad), &ctx);
    assert!(!h.open);
    let _ = h.shortcut("padHomeOpen", true, &ctx);
    let _ = h.shortcut("padHome", true, &ctx);
    assert!(!h.open);
    ctx.locking = false;
    let _ = h.shortcut("padHomeOpen", true, &ctx);
    assert!(h.open);
    ctx.locking = true;
    let _ = h.shortcut("padHomeClose", true, &ctx);
    assert!(!h.open);
}

#[test]
fn dither_setting() {
    assert!(dither_on(&ctx()));
    let mut config = Config::default();
    config.gamepad.art.dither = false;
    assert!(!dither_on(&Ctx::new(Arc::new(config))));
}

#[test]
fn the_home_stays_shut_while_a_question_blocks_the_pad() {
    use crate::panels::gamepad::TEST_BLOCKED;
    let ctx = ctx();
    let mut h = PadHome::default();
    TEST_BLOCKED.set(true);
    let _ = h.shortcut("padHome", true, &ctx);
    let _ = h.update(Message::Request(Request::Open), &ctx);
    assert!(!h.open);
    TEST_BLOCKED.set(false);
    let _ = h.update(Message::Request(Request::Open), &ctx);
    assert!(h.open);
    TEST_BLOCKED.set(true);
    let _ = h.update(Message::Request(Request::Close), &ctx);
    assert!(!h.open);
    TEST_BLOCKED.set(false);
}

fn down(h: &mut PadHome, key: Named, code: Code, ctx: &Ctx) {
    let _ = h.update(
        Message::Key(Key::Named(key), Physical::Code(code), false, false),
        ctx,
    );
}

fn esc(h: &mut PadHome, ctx: &Ctx) {
    down(h, Named::Escape, Code::Escape, ctx);
}

/// A home that gamepad mode has just opened.
fn opened_itself(ctx: &Ctx) -> PadHome {
    let mut h = PadHome::default();
    let state = gamepad::State {
        mode: Mode::Pad,
        ..gamepad::State::default()
    };
    let _ = h.gamepad(&state, ctx);
    h
}

#[test]
fn a_home_that_opened_itself_does_not_take_a_key_at_once() {
    let ctx = ctx();
    let mut h = opened_itself(&ctx);
    // not even drawn yet, then just drawn
    esc(&mut h, &ctx);
    let _ = h.update(Message::KeyUp(Physical::Code(Code::Escape)), &ctx);
    let _ = h.update(Message::Drawn, &ctx);
    esc(&mut h, &ctx);
    assert!(h.open, "a key typed as the home opened acted on it");
}

#[test]
fn it_takes_keys_once_it_has_been_up_a_moment() {
    let ctx = ctx();
    let mut h = opened_itself(&ctx);
    let _ = h.update(Message::Drawn, &ctx);
    h.wait.as_mut().unwrap().arm.backdate();
    esc(&mut h, &ctx);
    assert!(!h.open);
}

#[test]
fn a_key_held_since_the_wait_does_not_act_after_it() {
    let ctx = ctx();
    let mut h = opened_itself(&ctx);
    let _ = h.update(Message::Drawn, &ctx);
    esc(&mut h, &ctx);
    h.wait.as_mut().unwrap().arm.backdate();
    // the toolkit sends a held key's repeat as a fresh press
    esc(&mut h, &ctx);
    assert!(h.open);
    h.wait.as_mut().unwrap().arm.backdate();
    let _ = h.update(Message::KeyUp(Physical::Code(Code::Escape)), &ctx);
    esc(&mut h, &ctx);
    assert!(!h.open);
}

#[test]
fn a_home_opened_by_hand_takes_keys_at_once() {
    let ctx = ctx();
    let mut h = PadHome::default();
    let _ = h.shortcut("padHomeOpen", true, &ctx);
    esc(&mut h, &ctx);
    assert!(!h.open);
}

/// Another root widget is a new tree: the window would lose its open and close animation.
#[test]
fn the_view_keeps_its_widgets_when_the_wait_ends() {
    let ctx = ctx();
    let mut h = opened_itself(&ctx);
    let key = SurfaceKey {
        panel: "padHome",
        key: "main".into(),
        output: None,
    };
    let waiting = h.view(&key, &ctx).as_widget().tag();
    let _ = h.update(Message::Drawn, &ctx);
    h.wait.as_mut().unwrap().arm.backdate();
    esc(&mut h, &ctx);
    assert!(h.wait.is_none());
    assert!(h.view(&key, &ctx).as_widget().tag() == waiting);
}
