use std::sync::Arc;

use super::*;
use crate::config::Config;
use crate::services::clipboard::store::Kind;

fn ctx() -> Ctx {
    Ctx::new(Arc::new(Config::default()))
}

fn entry(id: u64, kind: Kind, preview: &str, time: u64, pinned: bool) -> EntryInfo {
    EntryInfo {
        id,
        kind,
        preview: preview.into(),
        time,
        pinned,
        size: 100,
        mime: "text/plain".into(),
        path: PathBuf::from("/nonexistent"),
        dimensions: None,
    }
}

fn state(entries: Vec<EntryInfo>) -> Arc<State> {
    Arc::new(State {
        entries,
        ..State::default()
    })
}

#[test]
fn pinned_entries_come_first_and_the_rest_are_numbered_from_one() {
    let entries = vec![
        entry(1, Kind::Text, "old", 100, false),
        entry(2, Kind::Text, "pinned old", 50, true),
        entry(3, Kind::Text, "new", 300, false),
        entry(4, Kind::Text, "pinned new", 200, true),
    ];
    let rows = model::rows(&entries, "");
    let order: Vec<u64> = rows.iter().map(|r| r.entry.id).collect();
    assert_eq!(order, [4, 2, 3, 1], "pins first, each newest first");
    let numbers: Vec<usize> = rows.iter().map(|r| r.number).collect();
    assert_eq!(numbers, [0, 0, 1, 2], "pinned rows carry no number");
}

#[test]
fn only_nine_rows_are_numbered() {
    let entries: Vec<EntryInfo> = (0..12)
        .map(|i| entry(i, Kind::Text, "x", 1000 - i, false))
        .collect();
    let numbers: Vec<usize> = model::rows(&entries, "").iter().map(|r| r.number).collect();
    assert_eq!(&numbers[..9], &[1, 2, 3, 4, 5, 6, 7, 8, 9]);
    assert_eq!(&numbers[9..], &[0, 0, 0]);
}

#[test]
fn typing_filters_and_marks_the_match() {
    let entries = vec![
        entry(1, Kind::Text, "nix build .#cakeos", 3, false),
        entry(2, Kind::Text, "https://search.NIXos.org/", 2, false),
        entry(3, Kind::Text, "ssh host", 1, false),
    ];
    let rows = model::rows(&entries, "nix");
    assert_eq!(rows.iter().map(|r| r.entry.id).collect::<Vec<_>>(), [1, 2]);
    assert_eq!(rows[0].matched, Some((0, 3)));
    assert_eq!(rows[1].matched, Some((15, 18)), "case is ignored");
    assert!(model::rows(&entries, "zzz").is_empty());
    assert_eq!(model::rows(&entries, "  ").len(), 3, "blank types nothing");
}

#[test]
fn sizes_and_footer_read_plainly() {
    assert_eq!(model::size_text(512), "512 B");
    assert_eq!(model::size_text(96 * 1024), "96 KiB");
    assert_eq!(model::size_text(1_887_437), "1.8 MiB");
    assert_eq!(
        model::footer(38, 200, 7),
        "38 kept of 200 · entries leave after 7 days · pinned ones stay"
    );
    let (cut, was) = model::excerpt("abcdef", 3);
    assert_eq!((cut.as_str(), was), ("abc…", true));
    assert_eq!(model::excerpt("abc", 3), ("abc".to_owned(), false));
}

#[test]
fn a_copy_shows_up_with_the_state_and_a_digit_picks_it_without_typing_it() {
    let mut r = Reliquary::default();
    let _ = r.update(
        Message::State(state(vec![entry(7, Kind::Text, "hello", 10, false)])),
        &ctx(),
    );
    let _ = r.show();
    assert!(r.open);
    assert_eq!(r.rows().len(), 1);
    // `1` with nothing typed asks for row 0 instead of filling the field
    let task = r.input("1".into());
    drop(task);
    assert!(r.query.is_empty());
    // with text typed, a digit is text
    let _ = r.input("h".into());
    let _ = r.input("h1".into());
    assert_eq!(r.query, "h1");
}

#[test]
fn the_panel_is_gone_while_the_session_is_locked() {
    let mut r = Reliquary::default();
    let _ = r.update(
        Message::State(state(vec![entry(1, Kind::Text, "hunter2", 1, false)])),
        &ctx(),
    );
    let _ = r.show();
    let _ = r.input("hun".into());
    r.full = Some((1, "the whole entry".into()));
    r.detail = true;
    assert_eq!(r.wanted(&ctx()).len(), 1, "unlocked: the panel is up");
    let mut locked = ctx();
    locked.locking = true;
    assert!(r.wanted(&locked).is_empty(), "no surface while locking");
    // the core tells it with any event once `Ctx::locking` is on
    let _ = r.event(&Event::Config, &locked);
    assert!(!r.open && !r.mapped);
    assert!(
        r.query.is_empty() && r.full.is_none() && !r.detail,
        "nothing is kept in the panel"
    );
    assert!(r.wanted(&ctx()).is_empty(), "and it does not come back by itself");
}

#[test]
fn nothing_of_the_history_stays_after_the_panel_is_switched_off() {
    let mut r = Reliquary::default();
    let _ = r.update(
        Message::State(state(vec![entry(1, Kind::Text, "x", 1, false)])),
        &ctx(),
    );
    let _ = r.event(&Event::Enabled(false), &ctx());
    assert!(r.state.entries.is_empty() && r.thumbs.is_empty());
}

#[test]
fn ipc_is_refused_under_the_lock_and_toggles_otherwise() {
    use crate::ipc::Call;
    let checked = Call::new("clipboard", "toggle", &[])
        .check()
        .expect("the clipboard target takes toggle");
    let mut r = Reliquary::default();
    let mut locked = ctx();
    locked.locking = true;
    assert!(matches!(r.ipc(&checked, &locked), Answer::Done(Err(_), _)));
    assert!(!r.open);
    let _ = r.ipc(&checked, &ctx());
    assert!(r.open);
    let _ = r.ipc(&checked, &ctx());
    assert!(!r.open, "toggle closes it again");
}

#[test]
fn the_pad_has_a_row_id_for_every_entry_and_reads_it_back() {
    assert_eq!(pad::row_index(&pad::row_id(5)), Some(5));
    assert_eq!(pad::row_index(&FIELD_ID.into()), None);
}

#[test]
fn escape_steps_back_before_it_closes() {
    let mut r = Reliquary::default();
    let _ = r.show();
    r.detail = true;
    r.info = true;
    let esc = || Key::Named(Named::Escape);
    let _ = r.key(esc(), Modifiers::empty(), false, &ctx());
    assert!(!r.info && r.detail && r.open);
    let _ = r.key(esc(), Modifiers::empty(), false, &ctx());
    assert!(!r.detail && r.open);
    let _ = r.key(esc(), Modifiers::empty(), false, &ctx());
    assert!(!r.open);
}

/// Something is copied while a row is held: everything moves down, and nothing is picked.
#[test]
fn a_held_entry_stays_itself_when_something_is_copied() {
    let list = |n: u64| {
        let all = (1..=n).map(|i| entry(i, Kind::Text, &format!("entry {i}"), i, false));
        Reliquary {
            open: true,
            state: state(all.collect()),
            ..Default::default()
        }
    };
    let (before, after, c) = (list(3), list(4), ctx());
    let said = haiiro_iced::testing::held(
        haiiro_iced::iced::Size::new(760., 420.),
        || view::window(&before, &c, 400.),
        || view::window(&after, &c, 400.),
    );
    let picks = |m: &[Message]| m.iter().any(|m| matches!(m, Message::Activate(_)));
    assert!(said.iter().any(|(was, _)| picks(was)));
    for (was, got) in said {
        assert!(!picks(&got), "pressed {was:?}, picked {got:?}");
    }
}

/// A small file can hold a great many pixels: past the limit there is no thumbnail.
#[test]
fn a_picture_that_unpacks_too_large_is_not_decoded() {
    let tmp = tempfile::tempdir().unwrap();
    let file = tmp.path().join("entry");
    let png = ::image::ImageFormat::Png;
    ::image::RgbaImage::new(200, 100)
        .save_with_format(&file, png)
        .unwrap();
    let small = decode(&file, (50, 50), DECODED_BYTES).expect("an ordinary one");
    assert_eq!(small.dimensions(), (50, 25));
    assert!(decode(&file, (50, 50), 200 * 100 * 4 - 1).is_none());
}

/// The field sees a Delete first: one that took a character forgets no entry.
#[test]
fn a_delete_in_the_filter_forgets_nothing() {
    let mut r = Reliquary {
        query: "ab".into(),
        ..Default::default()
    };
    let _ = r.input("b".into());
    assert!(!r.edited, "only what the field says counts");
    let _ = r.update(Message::Input("".into()), &ctx());
    assert!(r.edited);
    r.open = true;
    let delete = || Key::Named(Named::Delete);
    assert_eq!(r.key(delete(), Modifiers::CTRL, true, &ctx()).units(), 0);
    assert!(!r.edited);
    assert_eq!(r.key(delete(), Modifiers::CTRL, true, &ctx()).units(), 1, "clear");
}
