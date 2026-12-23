use super::*;

const JACQUARD: &[u8] = include_bytes!("../../../../../resources/fonts/haiiro/Jacquard24-Regular.ttf");

#[test]
#[ignore = "the helper of the other tests"]
fn serve_for_a_test() {
    serve_as_a_test();
}

fn go() -> AtomicBool {
    AtomicBool::new(false)
}

fn jacquard() -> Arc<Vec<u8>> {
    Arc::new(JACQUARD.to_vec())
}

#[test]
fn a_helper_says_what_the_program_would() {
    let told = face(jacquard(), &go()).unwrap();
    assert_eq!(told, font::read(JACQUARD).unwrap());
    let ask = Ask::Draw {
        rows: vec![(48.0, "Ag".into()), (48.0, String::new())],
        cells: vec!['A', 'b'],
        cell: 44.0,
        ink: 0xe0def4,
    };
    let drawn = pictures(&ask, jacquard(), &go()).unwrap();
    let mut pen = Pen::new(jacquard()).unwrap();
    let line = pen.draw("Ag", 48.0, 0xe0def4).unwrap();
    assert_eq!(drawn.len(), 4);
    assert_eq!(drawn[0].as_ref().unwrap().rgba, line.rgba);
    assert!(drawn[1].is_none() && drawn[2].is_some() && drawn[3].is_some());
}

#[test]
fn a_helper_that_never_ends_is_killed() {
    let at = Instant::now();
    assert_eq!(
        pictures(&Ask::Hang, jacquard(), &go()).err().as_deref(),
        Some(TOO_MUCH)
    );
    assert!(at.elapsed() < WAIT + Duration::from_secs(3), "{:?}", at.elapsed());
}

#[test]
fn a_helper_that_takes_all_the_memory_ends() {
    assert_eq!(
        pictures(&Ask::Hog, jacquard(), &go()).err().as_deref(),
        Some(TOO_MUCH)
    );
}

/// Leaving the file doesn't leave its helper working.
#[test]
fn a_stopped_helper_is_killed_at_once() {
    let stop = Arc::new(AtomicBool::new(false));
    let other = stop.clone();
    let at = Instant::now();
    std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(100));
        other.store(true, Ordering::Relaxed);
    });
    assert_eq!(
        pictures(&Ask::Hang, jacquard(), &stop).err().as_deref(),
        Some(STOPPED)
    );
    assert!(at.elapsed() < Duration::from_secs(3), "{:?}", at.elapsed());
}

/// `fontdb` wants a PostScript name, `ttf-parser` doesn't: the stage says it can't draw.
#[test]
fn a_font_that_reads_but_cannot_be_drawn_says_so() {
    // its `name` table renumbered: the postscript name (6) gone
    let mut data = JACQUARD.to_vec();
    let tables = u16::from_be_bytes([data[4], data[5]]) as usize;
    let word = |d: &[u8], at: usize| u32::from_be_bytes(d[at..at + 4].try_into().unwrap()) as usize;
    let name = (0..tables)
        .map(|t| 12 + 16 * t)
        .find(|&r| &data[r..r + 4] == b"name")
        .map(|r| word(&data, r + 8))
        .unwrap();
    let records = u16::from_be_bytes([data[name + 2], data[name + 3]]) as usize;
    for r in 0..records {
        let id = name + 6 + 12 * r + 6;
        if u16::from_be_bytes([data[id], data[id + 1]]) == 6 {
            data[id..id + 2].copy_from_slice(&300u16.to_be_bytes());
        }
    }
    let data = Arc::new(data);
    assert!(face(data.clone(), &go()).is_ok());
    let ask = Ask::Thumbnail {
        width: 64,
        height: 36,
    };
    assert_eq!(pictures(&ask, data, &go()).err().as_deref(), Some(CANNOT_DRAW));
}

/// Jacquard with every letter as wide as a font can say.
fn wide() -> Arc<Vec<u8>> {
    let mut data = JACQUARD.to_vec();
    let word = |d: &[u8], at: usize| u32::from_be_bytes(d[at..at + 4].try_into().unwrap()) as usize;
    let half = |d: &[u8], at: usize| u16::from_be_bytes([d[at], d[at + 1]]) as usize;
    let table = |d: &[u8], tag: &[u8]| {
        (0..half(d, 4))
            .map(|t| 12 + 16 * t)
            .find(|&r| &d[r..r + 4] == tag)
            .map(|r| word(d, r + 8))
            .unwrap()
    };
    let metrics = half(&data, table(&data, b"hhea") + 34);
    let hmtx = table(&data, b"hmtx");
    for m in 0..metrics {
        data[hmtx + 4 * m..hmtx + 4 * m + 2].copy_from_slice(&u16::MAX.to_be_bytes());
    }
    Arc::new(data)
}

/// A page is many pictures: each may hold only its own, or a wide face takes gigabytes.
#[test]
fn a_picture_holds_no_more_than_itself() {
    let ask = Ask::Draw {
        rows: vec![(96.0, "Sphinx of black quartz".into()); 3],
        cells: "ABCDEFGH".chars().collect(),
        cell: 44.0,
        ink: 0xe0def4,
    };
    let drawn = pictures(&ask, wide(), &go()).unwrap();
    for b in drawn.iter().flatten() {
        assert_eq!(b.rgba.capacity(), b.rgba.len(), "{}x{}", b.width, b.height);
    }
    // a letter's cell is a few letters wide at most, whatever the face says
    for b in drawn[3..].iter().flatten() {
        assert!(b.width <= 44 * 3, "{}", b.width);
    }
    assert!(drawn[3].is_some());
}
