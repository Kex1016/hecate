//! Drawing the controller home: the board "controller home, interactive" (1600 x 860 window,
//! 1520 x 200 hero band, 192 x 288 covers in rows of six).

use haiiro_iced::iced;
use haiiro_iced::pad::{self, Actions, Glyph, Look, Scale};
use haiiro_iced::tokens::{Ink, alpha};
use haiiro_iced::{Frame, Pixelate, body, checker};
use iced::widget::{Column, Row, Space, column, container, image, row, stack};
use iced::{Alignment, Background, Border, Element, Length, Padding};

use super::launch::TileState;
use super::model::{self, COLUMNS, Filter, PAGES, Page, VISIBLE_ROWS};
use super::{HERO, Message, PadHome, dither_on};
use crate::core::panel::Ctx;
use crate::panels::common;
use crate::services::games::Game;

const WINDOW: (f32, f32) = (1600., 860.);
/// The window less its padding, the tab row, the hint strip and the gaps between them.
const PAGE_HEIGHT: f32 = WINDOW.1 - 40. - 40. - 32. - 2. * 20. - 28.;
const TILE_PAD: f32 = 16.;
/// Gap between covers, and the room left of the row for the focused tile's `»` (the board's).
const GAP: f32 = 24.;
const MARK_ROOM: f32 = 32.;

fn md(s: impl Into<String>) -> haiiro_iced::Line {
    body(s).size(24.)
}

fn sm(s: impl Into<String>) -> haiiro_iced::Line {
    body(s)
}

fn hints<'a>(home: &PadHome, actions: Actions) -> Element<'a, Message> {
    pad::hints(&actions, home.pad.kind())
}

fn bordered<'a>(
    content: impl Into<Element<'a, Message>>,
    ink: Ink,
    width: f32,
    fill: Option<Ink>,
) -> container::Container<'a, Message> {
    container(content).style(move |_| container::Style {
        border: Border {
            color: ink.color(),
            width,
            radius: 0.into(),
        },
        background: fill.map(|f| Background::Color(f.color())),
        ..container::Style::default()
    })
}

/// One cover tile: art, name, a line under it. Focused: rose 3px frame and `»` beside it.
fn tile<'a>(
    home: &'a PadHome,
    game: &'a Game,
    focused: bool,
    meta: String,
    state: TileState,
    dither: bool,
) -> Element<'a, Message> {
    let (w, h) = home.cover_key().size();
    let (w, h) = (w as f32, h as f32);
    let art: Element<'a, Message> = match home.cover(&game.id) {
        Some(a) => {
            let h_ = if focused || !dither {
                a.original.clone()
            } else {
                a.dithered.clone()
            };
            image(h_)
                .width(w)
                .height(h)
                .filter_method(image::FilterMethod::Nearest)
                .into()
        }
        None => checker(Ink::Overlay, Ink::Surface).size(w, h).into(),
    };
    let (meta, meta_ink) = match state {
        TileState::Starting => ("starting…".to_owned(), Ink::Gold),
        TileState::Failed => ("didn't start".to_owned(), Ink::Love),
        TileState::Running(_) => ("running".to_owned(), Ink::Foam),
        TileState::Idle => (meta, Ink::Muted),
    };
    let inner = column![
        art,
        md(game.title.clone())
            .ink(if focused { Ink::Rose } else { Ink::Text })
            .width(w)
            .truncate(),
        sm(meta).ink(meta_ink).width(w).truncate(),
    ]
    .spacing(8.);
    // the kit's focus frame (rose, 3px, `»` outside) goes over the tile's hairline
    let card = bordered(inner, Ink::HighlightMed, 2., Some(Ink::Surface)).padding(TILE_PAD);
    pad::frame(card, focused, Look::Tile)
}

fn covers<'a>(
    home: &'a PadHome,
    ctx: &'a Ctx,
    tiles: &[usize],
    focus: usize,
    meta: impl Fn(&Game) -> String,
) -> Element<'a, Message> {
    let games = &home.library.games;
    let dither = dither_on(ctx);
    let mut r = Row::new().spacing(GAP).padding(Padding {
        left: MARK_ROOM,
        ..Padding::ZERO
    });
    for (n, &i) in tiles.iter().enumerate() {
        let g = &games[i];
        r = r.push(tile(
            home,
            g,
            n == focus,
            meta(g),
            home.tile_state(g, ctx),
            dither,
        ));
    }
    r.into()
}

fn tabs<'a>(page: Page) -> Element<'a, Message> {
    let glyph = |g| pad::glyph_ink(g, Scale::X1, Ink::Subtle.color());
    let mut r = Row::new().spacing(32.).align_y(Alignment::Center);
    for p in PAGES {
        let on = p == page;
        let word = md(p.label()).ink(if on { Ink::Rose } else { Ink::Subtle });
        r = r.push(if on {
            bordered(word, Ink::Rose, 2., None).padding(Padding::from([2., 10.]))
        } else {
            container(word).padding(Padding::from([2., 10.]))
        });
    }
    row![
        glyph(Glyph::Lb),
        r,
        glyph(Glyph::Rb),
        Space::new().width(Length::Fill),
        sm("gamepad mode · any key or mouse leaves it").ink(Ink::Muted),
    ]
    .spacing(32.)
    .align_y(Alignment::Center)
    .into()
}

fn hero<'a>(home: &'a PadHome, ctx: &'a Ctx, game: &'a Game) -> Element<'a, Message> {
    let kind = home.pad.kind();
    let state = home.tile_state(game, ctx);
    let band: Element<'a, Message> = match home.hero(&game.id) {
        Some(a) => image(a.original.clone())
            .width(HERO.0 as f32)
            .height(HERO.1 as f32)
            .content_fit(iced::ContentFit::Cover)
            .filter_method(image::FilterMethod::Nearest)
            .into(),
        None => checker(Ink::Overlay, Ink::Base)
            .size(HERO.0 as f32, HERO.1 as f32)
            .into(),
    };
    let mut line = vec![model::source_label(game.id.source).to_owned()];
    line.push(format!(
        "last played {}",
        model::ago(game.last_played, super::now_unix())
    ));
    if let Some(p) = model::playtime(game.playtime) {
        line.push(p);
    }
    let text = column![
        sm(line.join(" · ")).ink(Ink::Muted),
        body(game.title.clone()).size(48.).truncate().width(Length::Fill),
        pad::hints(&Actions::new().a(state.action()).y("details"), kind),
    ]
    .spacing(10.);
    let panel = container(text)
        .width(600.)
        .height(Length::Fill)
        .padding(Padding::from([20., 28.]))
        .align_y(Alignment::Center)
        .style(|_| container::Style {
            background: Some(Background::Color(alpha(Ink::Base.color(), 0.88))),
            border: Border {
                color: Ink::HighlightMed.color(),
                width: 0.,
                radius: 0.into(),
            },
            ..container::Style::default()
        });
    bordered(stack![band, panel], Ink::HighlightMed, 2., None)
        .width(HERO.0 as f32)
        .height(HERO.1 as f32)
        .into()
}

fn home_page<'a>(home: &'a PadHome, ctx: &'a Ctx) -> Element<'a, Message> {
    let games = &home.library.games;
    let tiles = model::continue_row(games);
    let Some(focused) = home.model.focused(games) else {
        return empty(home);
    };
    let now = super::now_unix();
    column![
        hero(home, ctx, focused),
        body("CONTINUE").ink(Ink::Muted),
        covers(home, ctx, &tiles, home.model.home_focus, |g| {
            model::ago(g.last_played, now)
        }),
    ]
    .spacing(20.)
    .into()
}

fn games_page<'a>(home: &'a PadHome, ctx: &'a Ctx) -> Element<'a, Message> {
    let games = &home.library.games;
    let m = &home.model;
    let tiles = model::games_page(games, m.filter, m.sort);
    let mut chips = Row::new().spacing(16.).align_y(Alignment::Center);
    for f in Filter::ALL {
        let on = f == m.filter;
        let word = md(f.label()).ink(if on { Ink::Text } else { Ink::Subtle });
        chips = chips.push(
            bordered(
                word,
                if on { Ink::Pine } else { Ink::HighlightMed },
                2.,
                on.then_some(Ink::Pine),
            )
            .padding(Padding::from([2., 12.])),
        );
    }
    let rows = tiles.len().div_ceil(COLUMNS).max(1);
    let head = row![
        chips,
        hints(home, Actions::new().menu("filter")),
        Space::new().width(Length::Fill),
        sm(format!(
            "sorted by {} · row {} of {}",
            m.sort.label(),
            (m.games_focus / COLUMNS + 1).min(rows),
            rows
        ))
        .ink(Ink::Muted),
        hints(home, Actions::new().x("sort")),
    ]
    .spacing(24.)
    .align_y(Alignment::Center);
    if tiles.is_empty() {
        return column![head, empty(home)].spacing(20.).into();
    }
    let mut grid = Column::new().spacing(20.);
    for r in m.games_top..(m.games_top + VISIBLE_ROWS).min(rows) {
        let from = r * COLUMNS;
        let to = (from + COLUMNS).min(tiles.len());
        let focus = m
            .games_focus
            .checked_sub(from)
            .filter(|&f| f < COLUMNS)
            .unwrap_or(usize::MAX);
        grid = grid.push(covers(home, ctx, &tiles[from..to], focus, |g| {
            // the chips say the source; the narrow tile keeps play time and size
            let mut parts: Vec<String> = model::playtime(g.playtime).into_iter().collect();
            parts.extend(model::size(g.size_bytes));
            if parts.is_empty() {
                parts.push(model::source_label(g.id.source).to_owned());
            }
            parts.join(" · ")
        }));
    }
    column![head, grid].spacing(20.).into()
}

fn empty<'a>(home: &'a PadHome) -> Element<'a, Message> {
    let words = if home.library.loaded {
        "No games yet. Steam games and desktop entries in the Game category show up here."
    } else {
        "Looking for games…"
    };
    container(md(words).ink(Ink::Subtle)).center(Length::Fill).into()
}

fn hand_over<'a>(home: &'a PadHome, page: Page) -> Element<'a, Message> {
    let (what, _) = page.hands_over().unwrap_or(("", &[]));
    container(
        column![
            md(format!("{} opens {what}", page.label())),
            hints(home, Actions::new().a(format!("open {what}")).tabs("other pages")),
        ]
        .spacing(16.)
        .align_x(Alignment::Center),
    )
    .center(Length::Fill)
    .into()
}

fn details<'a>(home: &'a PadHome, ctx: &'a Ctx, game: &'a Game) -> Element<'a, Message> {
    let state = home.tile_state(game, ctx);
    let (cw, ch) = super::COVER;
    let cover: Element<'a, Message> = match home.big_cover(&game.id) {
        Some(a) => image(a.original.clone())
            .width(cw as f32)
            .height(ch as f32)
            .filter_method(image::FilterMethod::Nearest)
            .into(),
        None => checker(Ink::Overlay, Ink::Surface)
            .size(cw as f32, ch as f32)
            .into(),
    };
    let mut played = vec![];
    played.extend(model::playtime(game.playtime).map(|p| format!("{p} played")));
    played.push(format!(
        "last {}",
        model::ago(game.last_played, super::now_unix())
    ));
    let mut src = vec![format!("source: {}", model::source_label(game.id.source))];
    src.extend(model::size(game.size_bytes).map(|s| format!("{s} on disk")));
    let mut actions = Actions::new().a(state.action()).b("back");
    if matches!(game.launch, crate::services::games::Launch::Steam { .. }) {
        actions = actions.x("properties in steam");
    }
    let actions = hints(home, actions);
    Frame::new()
        .label(game.title.clone())
        .width(560.)
        .height(WINDOW.1)
        .gap(16.)
        .padding(Padding::from([24., 32.]))
        .push(cover)
        .push(md(played.join(" · ")))
        .push(sm(src.join(" · ")).ink(Ink::Muted))
        .push(Space::new().height(8.))
        .push(actions)
        .into()
}

pub fn view<'a>(home: &'a PadHome, ctx: &'a Ctx) -> Element<'a, Message> {
    let m = &home.model;
    let page: Element<'a, Message> = match m.page {
        Page::Home => home_page(home, ctx),
        Page::Games => games_page(home, ctx),
        p => hand_over(home, p),
    };
    let focused = m.focused(&home.library.games);
    let action = focused
        .map_or(TileState::Idle, |g| home.tile_state(g, ctx))
        .action();
    let mut foot = Actions::new().b("close").tabs("pages").shell("hold: square menu");
    if focused.is_some() {
        foot = foot.a(action).y("details");
    }
    let toast = home.toast.as_ref().map(|(t, _)| t.clone()).unwrap_or_default();
    let window = Frame::new()
        .label("hecate: ~/pad")
        .width(WINDOW.0)
        .height(WINDOW.1)
        .gap(20.)
        .padding(Padding::from([20., 40.]))
        .push(tabs(m.page))
        // the frame's column doesn't hand Fill down, so the page gets what is left of the
        // window by number: the hint strip stays at the foot, as on the board
        .push(container(page).height(PAGE_HEIGHT))
        .push(
            row![
                hints(home, foot),
                Space::new().width(Length::Fill),
                sm(toast).ink(Ink::Foam)
            ]
            .align_y(Alignment::Center),
        );
    let reduced = common::reduced_motion(ctx);
    let mut layers: Vec<Element<'a, Message>> = vec![
        common::veil(true, home.open.then_some(Message::Close)),
        container(
            Pixelate::new(window, home.open)
                .reduced_motion(reduced)
                .on_closed(Message::Closed),
        )
        .center(Length::Fill)
        .into(),
    ];
    if let (true, Some(g)) = (m.details, focused) {
        layers.push(common::veil(false, None));
        layers.push(
            container(
                Pixelate::new(details(home, ctx, g), home.open)
                    .index(1)
                    .reduced_motion(reduced),
            )
            .align_right(Length::Fill)
            .center_y(Length::Fill)
            .padding(Padding::from([0., 160.]))
            .into(),
        );
    }
    stack(layers).into()
}
