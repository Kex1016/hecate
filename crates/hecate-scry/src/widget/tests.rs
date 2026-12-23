//! The widget's state machine without a window: which path a file takes, and that the preview
//! never starts mpv until asked (X2 checks the same). Messages are fed by hand where a running
//! app would get them from tasks.

use std::path::Path;
use std::time::{Duration, Instant};

use super::*;

/// A small shared-mime-info for the tests (the Nix build sandbox has none): names only.
pub(crate) fn db() -> (tempfile::TempDir, Arc<MimeDb>) {
    let dir = tempfile::tempdir().unwrap();
    let m = dir.path().join("mime");
    std::fs::create_dir_all(&m).unwrap();
    std::fs::write(
        m.join("globs2"),
        "50:image/png:*.png\n50:image/gif:*.gif\n50:video/x-matroska:*.mkv\n\
         50:audio/mpeg:*.mp3\n50:audio/x-wav:*.wav\n50:text/plain:*.txt\n",
    )
    .unwrap();
    let db = Arc::new(MimeDb::from_dirs(&[m]));
    (dir, db)
}

fn scry(opts: Options) -> (tempfile::TempDir, Scry) {
    let (d, db) = db();
    (d, Scry::with_mime_db(opts, db))
}

fn png(path: &Path, w: u32, h: u32) {
    image::RgbaImage::from_fn(w, h, |x, y| image::Rgba([x as u8, y as u8, 90, 255]))
        .save(path)
        .unwrap();
}

fn gif(path: &Path) {
    use image::codecs::gif::GifEncoder;
    let mut enc = GifEncoder::new(std::fs::File::create(path).unwrap());
    let frames = (0..2).map(|i| {
        image::Frame::new(image::RgbaImage::from_pixel(
            8,
            6,
            image::Rgba([i * 200, 40, 90, 255]),
        ))
    });
    enc.encode_frames(frames).unwrap();
}

/// What a running app would do after `open`: pick, then feed the result back.
fn open(scry: &mut Scry, path: &Path) {
    let _ = scry.open(path);
    let pick = pick::pick(path, &scry.db);
    let _ = scry.update(Message::Picked(scry.generation, Arc::new(pick)));
}

/// Wait for the decode pool, then deliver its notification.
fn decoded(scry: &mut Scry, path: &Path) {
    let t = Instant::now();
    while matches!(scry.prefetch.get(path), Loaded::Pending) {
        assert!(t.elapsed() < Duration::from_secs(10), "decode timed out");
        std::thread::sleep(Duration::from_millis(5));
    }
    let _ = scry.update(Message::Decoded(path.to_path_buf()));
}

fn shown(scry: &Scry) -> Option<(u32, u32)> {
    let c = scry.cur.as_ref()?;
    c.derived
        .as_ref()
        .or(c.still.as_ref())
        .map(|s| (s.width, s.height))
}

#[test]
fn a_still_is_drawn_natively_in_both_modes() {
    let dir = tempfile::tempdir().unwrap();
    let f = dir.path().join("tarn.png");
    png(&f, 64, 40);
    for opts in [Options::full(), Options::preview()] {
        let (_db, mut s) = scry(opts);
        open(&mut s, &f);
        decoded(&mut s, &f);
        assert_eq!(s.draw(), Some(Draw::Native));
        assert_eq!(shown(&s), Some((64, 40)));
        assert!(s.player().is_none(), "a still never starts mpv");
        let info = s.info();
        assert_eq!(info.pixels, Some((64, 40)));
        assert_eq!(info.format, Some("PNG"));
        assert_eq!(info.draw, Some(Draw::Native));
    }
}

#[test]
fn the_preview_never_starts_mpv_until_asked() {
    let dir = tempfile::tempdir().unwrap();
    let video = dir.path().join("timelapse.mkv");
    // Matroska's magic, so the mime type is video by content too.
    std::fs::write(&video, [0x1a, 0x45, 0xdf, 0xa3, 0, 0, 0, 0]).unwrap();
    let anim = dir.path().join("loop.gif");
    gif(&anim);
    let song = dir.path().join("rain.mp3");
    std::fs::write(&song, b"ID3\x04\x00\x00\x00\x00\x00\x00").unwrap();
    let (_db, mut s) = scry(Options {
        poster: None,
        ..Options::preview()
    });
    for f in [&video, &anim, &song] {
        open(&mut s, f);
        assert_eq!(s.draw(), Some(Draw::Mpv), "{}", f.display());
        assert!(s.player().is_none(), "focus on {} started mpv", f.display());
    }
    assert_eq!(s.kind(), Some(Kind::Audio));
    // The animation's first frame is drawn natively meanwhile.
    open(&mut s, &anim);
    assert_eq!(s.kind(), Some(Kind::Animated));
    decoded(&mut s, &anim);
    assert_eq!(shown(&s), Some((8, 6)));
    assert!(s.player().is_none());
    // Toggling the path in a preview doesn't start it either.
    let _ = s.toggle_draw();
    assert_eq!(s.draw(), Some(Draw::Native));
    let _ = s.toggle_draw();
    assert_eq!(s.draw(), Some(Draw::Mpv));
    assert!(s.player().is_none());
    // `p` does: a player, or the reason there is none (no libmpv in the build sandbox).
    let _ = s.play();
    assert!(s.player().is_some() || s.player_error.is_some());
    eprintln!("player {:?}, error {:?}", s.player(), s.player_error);
    if let Some(p) = s.player().cloned() {
        assert!(s.is_playing());
        // Moving on stops it and keeps the one player for the next `p`.
        open(&mut s, &video);
        assert!(!s.is_playing());
        let _ = s.play();
        assert!(s.is_playing());
        // Same player: its Debug carries its id.
        assert_eq!(format!("{p:?}"), format!("{:?}", s.player().unwrap()));
        s.stop();
        assert!(!s.is_playing());
    }
}

#[test]
fn stale_results_are_dropped() {
    let dir = tempfile::tempdir().unwrap();
    let a = dir.path().join("a.png");
    let b = dir.path().join("b.png");
    png(&a, 4, 4);
    png(&b, 6, 6);
    let (_db, mut s) = scry(Options::full());
    let _ = s.open(&a);
    let old = s.generation;
    let _ = s.open(&b);
    let _ = s.update(Message::Picked(old, Arc::new(pick::pick(&a, &s.db))));
    assert!(s.cur.as_ref().unwrap().pick.is_none());
    let _ = s.update(Message::Meta(
        old,
        Arc::new(Meta {
            bytes: Some(1),
            ..Meta::default()
        }),
    ));
    assert!(s.cur.as_ref().unwrap().meta.is_none());
    // A decode of the file that was left is not shown either.
    let _ = s.update(Message::Decoded(a.clone()));
    assert_eq!(s.path(), Some(b.as_path()));
    assert!(s.cur.as_ref().unwrap().still.is_none());
}

#[test]
fn keys_drive_the_still_view() {
    let dir = tempfile::tempdir().unwrap();
    let f = dir.path().join("a.png");
    png(&f, 20, 10);
    let (_db, mut s) = scry(Options::full());
    open(&mut s, &f);
    decoded(&mut s, &f);
    s.actual_size();
    assert_eq!(s.still_view().scale, Some(1.0));
    s.zoom_in();
    assert_eq!(s.still_view().scale, Some(1.25));
    s.rotate_cw();
    assert_eq!(s.still_view().turns, 1);
    s.fit();
    assert_eq!(s.still_view().scale, None);
    s.cycle_background();
    assert_eq!(s.still_view().background, Background::Black);
    // A new file starts at fit, unturned, on the same background.
    open(&mut s, &f);
    assert_eq!(s.still_view().turns, 0);
    assert_eq!(s.still_view().background, Background::Black);
}

#[test]
fn flips_and_the_dither_make_a_new_still() {
    let dir = tempfile::tempdir().unwrap();
    let f = dir.path().join("a.png");
    png(&f, 9, 5);
    let (_db, mut s) = scry(Options::full());
    open(&mut s, &f);
    decoded(&mut s, &f);
    let still = s.cur.as_ref().unwrap().still.clone().unwrap();
    let _ = s.flip(true);
    assert!(s.cur.as_ref().unwrap().derived.is_none(), "made on a worker");
    let key = s.cur.as_ref().unwrap().derived_key;
    assert_eq!(key, (true, false, false));
    let flipped = derive_still(&still, key);
    let (
        iced::advanced::image::Handle::Rgba { pixels: a, .. },
        iced::advanced::image::Handle::Rgba { pixels: b, .. },
    ) = (&still.handle, &flipped.handle)
    else {
        panic!()
    };
    assert_eq!(a[0..4], b[8 * 4..9 * 4]);
    let _ = s.update(Message::Derived(s.generation, key, Arc::new(flipped)));
    assert!(s.cur.as_ref().unwrap().derived.is_some());
    // A result for another combination is ignored.
    let _ = s.set_dither(true);
    let _ = s.update(Message::Derived(s.generation, key, still.clone()));
    assert!(s.cur.as_ref().unwrap().derived.is_none());
    let d = derive_still(&still, (true, false, true));
    assert_eq!((d.width, d.height), (9, 5));
}

#[test]
fn a_load_waits_for_the_window_handles() {
    let dir = tempfile::tempdir().unwrap();
    let video = dir.path().join("v.mkv");
    std::fs::write(&video, [0x1a, 0x45, 0xdf, 0xa3, 0, 0, 0, 0]).unwrap();
    let (_db, mut s) = scry(Options::full());
    // What `attach` does before its task answers.
    s.attaching = true;
    open(&mut s, &video);
    assert!(
        s.player().is_none() && s.load_waiting,
        "mpv waits for the subsurface"
    );
    let _ = s.update(Message::Handles(None));
    assert!(!s.load_waiting);
    assert!(s.player().is_some() || s.player_error.is_some());
}

const JACQUARD: &[u8] = include_bytes!("../../../../resources/fonts/haiiro/Jacquard24-Regular.ttf");

#[test]
fn a_font_is_read_and_drawn_without_mpv() {
    let (_d, mut s) = scry(Options::full());
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("j.ttf");
    std::fs::write(&path, JACQUARD).unwrap();
    open(&mut s, &path);
    assert_eq!(s.kind(), Some(Kind::Font));
    assert!(!s.ready());
    assert!(s.font_job().is_none());
    // What the worker sends back.
    let _ = s.update(Message::Font(s.generation, Arc::new(font_view::load(&path))));
    assert_eq!(s.font_face().map(|f| f.family.as_str()), Some("Jacquard 24"));
    let (serial, job) = s.font_job().unwrap();
    assert_eq!(job.rows[0], (96, "Hecate at the crossroads".to_owned()));
    let shot = job.run();
    assert_eq!(shot.rows.len(), 5);
    assert!(
        shot.rows
            .iter()
            .all(|r| r.1.as_ref().is_some_and(|p| p.width > 0.0))
    );
    assert!(shot.cells.len() > 60);
    let _ = s.update(Message::Drawn(s.generation, serial, Arc::new(shot)));
    assert!(s.ready());
    // A font is never mpv's: not by `p`, not by `m`.
    let _ = s.play();
    let _ = s.toggle_draw();
    assert!(s.player().is_none());
    assert_eq!(s.info().font.unwrap().face.weight, 400);
}

#[test]
fn a_fonts_line_size_glyphs_and_paper_change_what_is_drawn() {
    let (_d, mut s) = scry(Options::full());
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("j.ttf");
    std::fs::write(&path, JACQUARD).unwrap();
    open(&mut s, &path);
    let _ = s.update(Message::Font(s.generation, Arc::new(font_view::load(&path))));
    let (first, plain) = s.font_job().unwrap();

    let _ = s.set_sample(Some("hello".into()));
    let (second, own) = s.font_job().unwrap();
    assert!(second > first, "an older picture must not land on a newer one");
    assert!(own.rows.iter().all(|r| r.1 == "hello"));
    let _ = s.set_sample(None);

    let _ = s.font_size(1);
    assert!(s.font_job().unwrap().1.scale > plain.scale);
    let _ = s.font_size(-1);
    assert_eq!(s.font_job().unwrap().1.scale, plain.scale);

    let count = s.font_face().unwrap().chars.len();
    let _ = s.toggle_glyphs();
    assert!(s.all_glyphs());
    let page = s.font_job().unwrap().1;
    assert!(page.rows.is_empty());
    assert_eq!(page.cells.len(), count.min(font_view::PAGE));
    let _ = s.glyph_page(1);
    assert_ne!(s.font_job().unwrap().1.cells.first(), page.cells.first());
    let _ = s.glyph_page(100);
    assert_eq!(s.glyph_range().unwrap().1, count);
    let _ = s.glyph_page(-100);
    assert_eq!(s.glyph_range().unwrap().0, 1);
    let _ = s.toggle_glyphs();

    let _ = s.set_font_background(FontBackground::Paper);
    assert_ne!(s.font_job().unwrap().1.ink, plain.ink);
}

#[test]
fn a_font_that_cannot_be_read_says_so() {
    let (_d, mut s) = scry(Options::preview());
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("web.woff2");
    std::fs::write(&path, b"wOF2 ....").unwrap();
    open(&mut s, &path);
    let _ = s.update(Message::Font(s.generation, Arc::new(font_view::load(&path))));
    assert!(s.ready());
    assert!(s.font_face().is_none() && s.font_job().is_none());
    assert!(s.font_error().unwrap().contains("web font"));
}
