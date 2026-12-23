use super::*;

fn line(x: f32, y: f32, w: f32, h: f32, text: &str) -> Line {
    Line {
        at: Rect { x, y, w, h },
        text: text.into(),
        confidence: 0.9,
    }
}

#[test]
fn wrapped_lines_are_one_paragraph() {
    let lines = [
        line(400., 100., 900., 22., "The new update improves battery"),
        line(400., 124., 600., 22., "life on laptops."),
        line(400., 200., 700., 22., "Another paragraph."),
    ];
    let p = paragraphs(&lines);
    assert_eq!(p.len(), 2);
    assert_eq!(p[0].text(), "The new update improves battery life on laptops.");
    assert_eq!(
        p[0].at,
        Rect {
            x: 400.,
            y: 100.,
            w: 900.,
            h: 46.
        }
    );
    assert_eq!(p[1].text(), "Another paragraph.");
}

/// Paragraphs on a web page: half a box apart or more (`<p>` margins).
#[test]
fn spaced_paragraphs_stay_apart() {
    let lines = [
        line(402., 103., 780., 28., "The new update improves battery life."),
        line(402., 147., 640., 28., "本日のアップデートでは、改善されました。"),
    ];
    assert_eq!(paragraphs(&lines).len(), 2);
}

#[test]
fn cjk_lines_join_without_a_space() {
    let lines = [
        line(0., 0., 400., 24., "よく来てくれた。北の森に"),
        line(0., 28., 300., 24., "古い神殿がある。"),
    ];
    assert_eq!(
        paragraphs(&lines)[0].text(),
        "よく来てくれた。北の森に古い神殿がある。"
    );
}

#[test]
fn side_by_side_and_different_sizes_stay_apart() {
    let lines = [
        // two buttons on one row
        line(408., 400., 100., 20., "Install now"),
        line(580., 400., 100., 20., "後で通知する"),
        // a heading over body text
        line(408., 40., 480., 40., "Release notes"),
        line(408., 90., 700., 18., "The new update"),
    ];
    let p = paragraphs(&lines);
    assert_eq!(p.len(), 4, "{p:?}");
}

#[test]
fn centred_lines_are_one_paragraph() {
    let lines = [
        line(800., 100., 320., 24., "Press any key"),
        line(840., 128., 240., 24., "to continue"),
    ];
    assert_eq!(paragraphs(&lines).len(), 1);
}

#[test]
fn paragraphs_come_in_reading_order() {
    let lines = [
        line(0., 0., 100., 20., "a"),
        line(0., 22., 100., 20., "b"),
        line(500., 10., 100., 20., "c"),
    ];
    let p = paragraphs(&lines);
    assert_eq!(p.iter().map(|p| p.text()).collect::<Vec<_>>(), ["a b", "c"]);
}

#[test]
fn unreadable_lines_are_weak() {
    // what the general model makes of Hangul and Cyrillic
    assert!(weak(&line(60., 40., 420., 30., "")));
    assert!(weak(&line(60., 100., 340., 30., "    .")));
    // fine readings
    assert!(!weak(&line(
        60.,
        40.,
        420.,
        30.,
        "오늘 서울의 날씨는 맑고 따뜻합니다."
    )));
    assert!(!weak(&line(0., 0., 60., 30., "OK")));
    assert!(!weak(&line(0., 0., 30., 30., "設")));
    // a low score
    let mut l = line(0., 0., 100., 20., "Hello");
    l.confidence = 0.2;
    assert!(weak(&l));
}

#[test]
fn languages_pick_their_script() {
    assert_eq!(Script::of_language("auto"), Script::General);
    assert_eq!(Script::of_language("ja"), Script::General);
    assert_eq!(Script::of_language("zh-TW"), Script::General);
    assert_eq!(Script::of_language("ko"), Script::Korean);
    assert_eq!(Script::of_language("ru"), Script::Cyrillic);
    assert_eq!(Script::of_language("uk"), Script::Cyrillic);
    assert_eq!(Script::of_language("ar"), Script::Arabic);
    assert_eq!(Script::of_language("th"), Script::Thai);
    assert_eq!(Script::of_language("hi"), Script::Devanagari);
}

#[test]
fn output_formats() {
    let p = paragraphs(&[
        line(1., 2., 30., 10., "a\tb"),
        line(1., 13., 20., 10., "c"),
        line(1., 60., 20., 10., "d"),
    ]);
    assert_eq!(tsv(&p), "1\t2\t30\t21\t0.900\ta b c\n1\t60\t20\t10\t0.900\td\n");
    assert_eq!(plain(&p), "a\tb\nc\n\nd");
}

/// What the recognizers really gave for one Russian and one Thai line.
#[test]
fn another_scripts_lookalikes_do_not_count() {
    assert!(!Script::Korean.wrote("CeroAHA B MocKBe conHeyHo"));
    assert!(!Script::Thai.wrote("QM λ±| =µ|= E|I [xL|F."));
    assert!(Script::Cyrillic.wrote("Сегодня в Москве"));
    assert!(Script::Korean.wrote("Steam 설정 메뉴"));

    let mut general = line(0., 0., 300., 30., "uun");
    general.confidence = 0.53;
    let mut thai = line(0., 0., 300., 30., "วันนี้อากาศดีมาก");
    thai.confidence = 0.97;
    assert!(replaces(&general, &thai, Script::Thai, false));
    let mut korean = line(0., 0., 300., 30., "CeroAHA");
    korean.confidence = 0.87;
    assert!(!replaces(&general, &korean, Script::Korean, true));
}

#[test]
fn arabic_comes_out_in_reading_order() {
    assert_eq!(
        logical_order("ةميدقلا ةنيدملا يف مكب ابحرم"),
        "مرحبا بكم في المدينة القديمة"
    );
    // numbers and Latin words keep their own order
    assert_eq!(logical_order("Steam 2 رادصإ"), "إصدار Steam 2");
    assert_eq!(logical_order("50% (ابحرم)"), "(مرحبا) 50%");
}

/// With a language set, a mixed line is taken whole even though the general model is surer of
/// its Latin half.
#[test]
fn the_chosen_language_keeps_mixed_lines() {
    let read = |text: &str, confidence| {
        let mut l = line(0., 0., 300., 30., text);
        l.confidence = confidence;
        l
    };
    for (general, mixed, script) in [
        ("Steam Deck OLED", "Steam Deck OLED 설정", Script::Korean),
        ("a YouTube Premium", "เปิด YouTube Premium", Script::Thai),
        ("O YouTube Premium", "Oткрыть YouTube Premium", Script::Cyrillic),
    ] {
        let (general, mixed) = (read(general, 0.99), read(mixed, 0.96));
        assert!(replaces(&general, &mixed, script, true), "{}", mixed.text);
        // only for the chosen language
        assert!(!replaces(&general, &mixed, script, false), "{}", mixed.text);
    }
    // Latin read as Cyrillic lookalikes proves nothing
    assert!(!Script::Cyrillic.appears_in("САТ МАТ НАТ"));
    assert!(!Script::Korean.appears_in("Steam Deck OLED"));
}

#[test]
fn arabic_keeps_addresses_accents_and_prices_whole() {
    for latin in [
        "user@mail.com",
        "https://a.b/c?q=1&r=_x",
        "Pokémon",
        "$50",
        "50€",
        "C++",
    ] {
        let visual = format!("{latin} ابحرم");
        assert_eq!(logical_order(&visual), format!("مرحبا {latin}"));
    }
    // a full stop left of a Latin word ends the Arabic sentence
    assert_eq!(logical_order(".Steam ابحرم"), "مرحبا Steam.");
}

/// Scores from the models: real Russian in lookalike capitals, and Latin read as Cyrillic.
#[test]
fn lookalike_capitals_need_a_score_close_to_the_latin_reading() {
    let read = |text: &str, confidence| {
        let mut l = line(0., 0., 300., 30., text);
        l.confidence = confidence;
        l
    };
    let replaced = |a, b| replaces(&a, &b, Script::Cyrillic, true);
    assert!(replaced(
        read("PECTOPAH COPT", 0.999),
        read("РЕСТОРАН СОРТ", 0.975)
    ));
    assert!(replaced(read("COK TOPT", 0.996), read("СОК ТОРТ", 0.898)));
    assert!(!replaced(read("CAT MAT HAT", 1.0), read("САТ МАТ НАТ", 0.70)));
    assert!(!replaced(read("MAKE A PACT", 0.96), read("МАКЕ А РАСТ", 0.76)));
}
