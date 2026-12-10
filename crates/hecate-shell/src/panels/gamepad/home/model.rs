//! What the controller home shows, as plain data: its pages, the continue row, the games page's
//! filter, sort and grid, and the words under each tile. No drawing and no I/O, so all of it is
//! tested without a surface.

use crate::services::games::{Game, GameId, Source};

/// Covers per row, on the continue row and the games page (the mockup's rows of six).
pub const COLUMNS: usize = 6;
/// Rows of covers the games page shows at once; focus scrolls it a row at a time.
pub const VISIBLE_ROWS: usize = 2;

/// The pages LB and RB move between.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum Page {
    #[default]
    Home,
    Games,
    /// The pad launcher (the launcher panel's pad layout, G6).
    Apps,
    /// The pad quick panel.
    Toggles,
    Media,
}

pub const PAGES: [Page; 5] = [Page::Home, Page::Games, Page::Apps, Page::Toggles, Page::Media];

impl Page {
    pub fn label(self) -> &'static str {
        match self {
            Page::Home => "home",
            Page::Games => "games",
            Page::Apps => "apps",
            Page::Toggles => "toggles",
            Page::Media => "media",
        }
    }

    /// LB (-1) or RB (+1), wrapping.
    pub fn step(self, by: i8) -> Page {
        let i = PAGES.iter().position(|p| *p == self).unwrap_or(0) as i32;
        let n = PAGES.len() as i32;
        PAGES[(i + by as i32).rem_euclid(n) as usize]
    }

    /// The panel a page hands over to, and the `hecate-shell msg` call that opens it.
    pub fn hands_over(self) -> Option<(&'static str, &'static [&'static str])> {
        match self {
            Page::Apps => Some(("the launcher", &["search", "toggle"])),
            Page::Toggles => Some(("the quick panel", &["sidebarRight", "open"])),
            Page::Media => Some(("media", &["mediaControls", "open"])),
            Page::Home | Page::Games => None,
        }
    }
}

/// The games page's source filter (Menu cycles it).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum Filter {
    #[default]
    All,
    /// Steam games and non-Steam shortcuts.
    Steam,
    Desktop,
}

impl Filter {
    pub const ALL: [Filter; 3] = [Filter::All, Filter::Steam, Filter::Desktop];

    pub fn label(self) -> &'static str {
        match self {
            Filter::All => "all",
            Filter::Steam => "steam",
            Filter::Desktop => "desktop",
        }
    }

    pub fn next(self) -> Filter {
        match self {
            Filter::All => Filter::Steam,
            Filter::Steam => Filter::Desktop,
            Filter::Desktop => Filter::All,
        }
    }

    pub fn keeps(self, game: &Game) -> bool {
        match self {
            Filter::All => true,
            Filter::Steam => matches!(game.id.source, Source::Steam | Source::SteamShortcut),
            Filter::Desktop => game.id.source == Source::Desktop,
        }
    }
}

/// The games page's order (X cycles it).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum Sort {
    #[default]
    LastPlayed,
    Title,
    PlayTime,
}

impl Sort {
    pub fn label(self) -> &'static str {
        match self {
            Sort::LastPlayed => "last played",
            Sort::Title => "title",
            Sort::PlayTime => "play time",
        }
    }

    pub fn next(self) -> Sort {
        match self {
            Sort::LastPlayed => Sort::Title,
            Sort::Title => Sort::PlayTime,
            Sort::PlayTime => Sort::LastPlayed,
        }
    }
}

/// The continue row: the six most recently played games, then (when fewer than six were ever
/// played) the rest of the library in its order. Indices into `games`.
pub fn continue_row(games: &[Game]) -> Vec<usize> {
    let mut played: Vec<usize> = (0..games.len())
        .filter(|&i| games[i].installed && games[i].last_played.is_some())
        .collect();
    played.sort_by(|&a, &b| {
        games[b]
            .last_played
            .cmp(&games[a].last_played)
            .then_with(|| title_order(&games[a], &games[b]))
    });
    played.truncate(COLUMNS);
    for (i, g) in games.iter().enumerate() {
        if played.len() >= COLUMNS {
            break;
        }
        if g.installed && !played.contains(&i) {
            played.push(i);
        }
    }
    played
}

/// The games page: installed games that pass the filter, in the chosen order. Indices into
/// `games`.
pub fn games_page(games: &[Game], filter: Filter, sort: Sort) -> Vec<usize> {
    let mut out: Vec<usize> = (0..games.len())
        .filter(|&i| games[i].installed && filter.keeps(&games[i]))
        .collect();
    out.sort_by(|&a, &b| {
        let (a, b) = (&games[a], &games[b]);
        let first = match sort {
            // never played goes last
            Sort::LastPlayed => b.last_played.unwrap_or(0).cmp(&a.last_played.unwrap_or(0)),
            Sort::Title => std::cmp::Ordering::Equal,
            Sort::PlayTime => b.playtime.unwrap_or(0).cmp(&a.playtime.unwrap_or(0)),
        };
        first.then_with(|| title_order(a, b))
    });
    out
}

fn title_order(a: &Game, b: &Game) -> std::cmp::Ordering {
    a.title
        .to_lowercase()
        .cmp(&b.title.to_lowercase())
        .then_with(|| a.id.cmp(&b.id))
}

/// A direction from the D-pad or the left stick (the kit's pad layer).
pub use haiiro_iced::pad::Dir;

/// Focus moved by `dir` on a grid of `len` tiles, `columns` wide. Stops at the edges (no wrap:
/// a held direction must not spin round the library). Down from a row onto a shorter last row
/// lands on its last tile.
pub fn grid_move(focus: usize, len: usize, columns: usize, dir: Dir) -> usize {
    if len == 0 {
        return 0;
    }
    let focus = focus.min(len - 1);
    let (row, col) = (focus / columns, focus % columns);
    let rows = len.div_ceil(columns);
    match dir {
        Dir::Left if col > 0 => focus - 1,
        Dir::Right if col + 1 < columns && focus + 1 < len => focus + 1,
        Dir::Up if row > 0 => focus - columns,
        Dir::Down if row + 1 < rows => (focus + columns).min(len - 1),
        _ => focus,
    }
}

/// The first row the games page shows so that the focused row is on screen, moving as little as
/// possible from `top`.
pub fn scroll_to(top: usize, focus: usize, columns: usize, visible: usize) -> usize {
    let row = focus / columns;
    if row < top {
        row
    } else if row >= top + visible {
        row + 1 - visible
    } else {
        top
    }
}

/// "2h ago", "yesterday", "3 days ago": when a game was last played, from `now` (unix seconds).
pub fn ago(last: Option<u64>, now: u64) -> String {
    let Some(last) = last.filter(|&t| t > 0) else {
        return "never played".into();
    };
    let s = now.saturating_sub(last);
    let (h, d) = (s / 3600, s / 86_400);
    match s {
        _ if s < 3600 => "just now".into(),
        _ if h < 24 => format!("{h}h ago"),
        _ if d < 2 => "yesterday".into(),
        _ if d < 7 => format!("{d} days ago"),
        _ if d < 14 => "last week".into(),
        _ if d < 30 => format!("{} weeks ago", d / 7),
        _ if d < 60 => "last month".into(),
        _ if d < 365 => format!("{} months ago", d / 30),
        _ => "over a year ago".into(),
    }
}

/// Play time from minutes: "41 h", "25 min".
pub fn playtime(minutes: Option<u64>) -> Option<String> {
    match minutes? {
        0 => None,
        m if m < 60 => Some(format!("{m} min")),
        m => Some(format!("{} h", m / 60)),
    }
}

/// Size on disk: "1.2 GB", "640 MB".
pub fn size(bytes: Option<u64>) -> Option<String> {
    let b = bytes.filter(|&b| b > 0)? as f64;
    const MB: f64 = 1_000_000.;
    const GB: f64 = 1_000_000_000.;
    Some(if b >= GB {
        format!("{:.1} GB", b / GB)
    } else {
        format!("{:.0} MB", (b / MB).max(1.))
    })
}

pub fn source_label(source: Source) -> &'static str {
    match source {
        Source::Steam => "steam",
        Source::SteamShortcut => "steam shortcut",
        Source::Desktop => "desktop",
    }
}

/// The home's state that isn't the library or the art.
#[derive(Debug, Clone, Default)]
pub struct Model {
    pub page: Page,
    /// Index into the continue row.
    pub home_focus: usize,
    /// Index into the games page list.
    pub games_focus: usize,
    /// First visible row of the games page.
    pub games_top: usize,
    pub filter: Filter,
    pub sort: Sort,
    /// The details window (Y) is open over the page.
    pub details: bool,
}

impl Model {
    /// The tiles of the page now (indices into the library).
    pub fn tiles(&self, games: &[Game]) -> Vec<usize> {
        match self.page {
            Page::Home => continue_row(games),
            Page::Games => games_page(games, self.filter, self.sort),
            _ => Vec::new(),
        }
    }

    /// The focused game, if the page has tiles.
    pub fn focused<'g>(&self, games: &'g [Game]) -> Option<&'g Game> {
        let tiles = self.tiles(games);
        let at = match self.page {
            Page::Home => self.home_focus,
            Page::Games => self.games_focus,
            _ => return None,
        };
        tiles
            .get(at.min(tiles.len().saturating_sub(1)))
            .map(|&i| &games[i])
    }

    pub fn move_focus(&mut self, games: &[Game], dir: Dir) {
        if self.details {
            return;
        }
        let len = self.tiles(games).len();
        match self.page {
            Page::Home => {
                if matches!(dir, Dir::Left | Dir::Right) {
                    self.home_focus = grid_move(self.home_focus, len, COLUMNS, dir);
                }
            }
            Page::Games => {
                self.games_focus = grid_move(self.games_focus, len, COLUMNS, dir);
                self.games_top = scroll_to(self.games_top, self.games_focus, COLUMNS, VISIBLE_ROWS);
            }
            _ => {}
        }
    }

    pub fn tab(&mut self, by: i8) {
        self.page = self.page.step(by);
        self.details = false;
    }

    /// Menu on the games page: the next source filter. Focus goes back to the first tile.
    pub fn cycle_filter(&mut self) {
        self.filter = self.filter.next();
        self.games_focus = 0;
        self.games_top = 0;
    }

    /// X on the games page: the next order, keeping the focused game focused.
    pub fn cycle_sort(&mut self, games: &[Game]) {
        let keep: Option<GameId> = self.focused(games).map(|g| g.id.clone());
        self.sort = self.sort.next();
        let tiles = self.tiles(games);
        self.games_focus = keep
            .and_then(|id| tiles.iter().position(|&i| games[i].id == id))
            .unwrap_or(0);
        self.games_top = scroll_to(0, self.games_focus, COLUMNS, VISIBLE_ROWS);
    }

    /// Keeps the focus on the same game (or in range) after the library changed.
    pub fn library_changed(&mut self, before: Option<GameId>, games: &[Game]) {
        let tiles = self.tiles(games);
        let len = tiles.len();
        let found = before.and_then(|id| tiles.iter().position(|&i| games[i].id == id));
        let clamp = |f: usize| f.min(len.saturating_sub(1));
        match self.page {
            Page::Home => self.home_focus = found.unwrap_or(clamp(self.home_focus)),
            Page::Games => {
                self.games_focus = found.unwrap_or(clamp(self.games_focus));
                self.games_top = scroll_to(
                    self.games_top.min(len.div_ceil(COLUMNS).saturating_sub(1)),
                    self.games_focus,
                    COLUMNS,
                    VISIBLE_ROWS,
                );
            }
            _ => {}
        }
        if found.is_none() && len == 0 {
            self.details = false;
        }
    }

    /// The games whose art should be in memory: the visible tiles plus one row each way.
    pub fn art_window(&self, games: &[Game]) -> Vec<usize> {
        let tiles = self.tiles(games);
        match self.page {
            Page::Home => tiles,
            Page::Games => {
                let from = self.games_top.saturating_sub(1) * COLUMNS;
                let to = ((self.games_top + VISIBLE_ROWS + 1) * COLUMNS).min(tiles.len());
                tiles.get(from..to).map(<[usize]>::to_vec).unwrap_or_default()
            }
            _ => Vec::new(),
        }
    }
}
