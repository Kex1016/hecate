use super::*;

fn row(text: &str, replaces: Range<usize>) -> Suggestion {
    Suggestion::new(text, Kind::Value, replaces)
}

#[test]
fn what_is_typed_can_neither_run_nor_leave_its_paste() {
    let typed = Typed::new("rm x\r\n\x1b[201~\u{9b}201~\u{85}\u{2028}\u{2029}\0\x7f é");
    assert_eq!(&*typed, "rm x[201~201~ é");
    assert_eq!(Typed::whole("for x in 1..2 {\n ls }"), None);
    assert_eq!(Typed::whole("ls é").as_deref(), Some("ls é"));
}

#[test]
fn a_label_shows_no_hidden_characters() {
    let row = row("a\u{202e}b\nc", 0..0).about("x\ty\x1b");
    assert_eq!((&*row.label, &*row.about), ("ab c", "x y"));
    let long = Suggestion::new(&"x".repeat(Suggestion::LABEL + 1), Kind::File, 0..0);
    assert_eq!(long.label.chars().count(), Suggestion::LABEL);
    assert_eq!(long.text.len(), Suggestion::LABEL + 1);
}

#[test]
fn facts_are_cleaned_and_few() {
    let mut row = row("a", 0..0).fact("si\u{202e}ze", &"x\n".repeat(300));
    let (word, says) = &row.facts[0];
    assert_eq!((&**word, says.chars().count()), ("size", 200));
    for _ in 0..9 {
        row = row.fact("more", "");
    }
    assert_eq!(row.facts.len(), Suggestion::FACTS);
}

#[test]
fn rows_that_dont_fit_the_line_are_left_out() {
    let told = Told::new("é ab c", 5, "/").unwrap();
    let list = |rows, word| List {
        rows,
        place: Some(Place {
            word,
            ..Place::default()
        }),
        ..List::new(1, Source::Shell)
    };
    #[allow(clippy::reversed_empty_ranges)]
    let fit = list(
        vec![
            row("abc", 3..5),
            row("in a letter", 1..5),
            row("before the cursor", 3..4),
            row("behind it", 3..6),
            row("outside", 3..90),
            row("backwards", 6..5),
            row("\n", 3..5),
            row("new", 5..5),
        ],
        0..90,
    )
    .fit(&told);
    let texts: Vec<&str> = fit.rows.iter().map(|r| &*r.text).collect();
    assert_eq!((texts, fit.place, fit.more), (vec!["abc", "new"], None, false));
    let many = list(vec![row("abc", 3..5); MOST_ROWS + 1], 3..5).fit(&told);
    assert_eq!((many.rows.len(), many.more), (MOST_ROWS, true));
    assert!(many.place.is_some());
}

#[test]
fn a_press_names_nothing_once_the_list_changed() {
    let line = Row {
        suggestion: row("a", 0..0),
        lit: vec![],
    };
    let mut popover = Popover {
        list: 1,
        rows: vec![line; 2],
        ..Popover::default()
    };
    let id = popover.id(1);
    assert!(popover.row(id).is_some());
    popover.list = 2;
    assert_eq!(popover.row(id), None);
    popover.rows.clear();
    assert_eq!((popover.row(popover.id(1)), popover.chosen()), (None, None));
}

#[test]
fn enter_takes_a_row_by_default_and_the_details_are_open() {
    let settings = Settings::default();
    assert_eq!(
        (settings.when, settings.details, settings.enter),
        (When::Typing, true, Enter::Chosen)
    );
}
