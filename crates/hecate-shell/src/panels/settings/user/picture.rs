//! Your picture: `~/.face`, the file display managers and other desktops read too.
//!
//! It is saved as a square PNG in its own colours; every place in the shell that shows it dithers
//! it to haiiro at the size it needs ([`portrait`]). A picture Home Manager put there is Nix's:
//! it is shown, never replaced.

use std::io::Read;
use std::path::{Path, PathBuf};

use ::image::{DynamicImage, ImageDecoder, ImageReader, RgbaImage, imageops};
use haiiro_iced::iced::widget::image::Handle;
use haiiro_iced::tokens::palette;

/// The saved picture is at most this wide and high.
pub const SIDE: u32 = 512;
/// The most a picture file may weigh, and measure.
const MOST_BYTES: u64 = 64 * 1024 * 1024;
const MOST_SIDE: u32 = 16_384;
const MOST_MEMORY: u64 = 512 * 1024 * 1024;
/// What is kept of a chosen picture while the square is picked.
const WORK: u32 = 1024;

/// The picture there is now.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Found {
    pub path: PathBuf,
    /// It comes from the Nix store, so the page leaves it alone.
    pub nix: bool,
}

/// The names a picture goes by, the one that is written first.
const NAMES: [&str; 2] = [".face", ".face.icon"];

/// `~/.face`, else `~/.face.icon`.
pub fn find(home: &Path) -> Option<Found> {
    NAMES.iter().map(|n| home.join(n)).find_map(|path| {
        let nix = from_nix(&path);
        (nix || path.is_file()).then_some(Found { path, nix })
    })
}

/// A link into the Nix store, directly or through others.
fn from_nix(path: &Path) -> bool {
    let store = |p: &Path| p.starts_with("/nix/store");
    std::fs::read_link(path).is_ok_and(|t| store(&t)) || std::fs::canonicalize(path).is_ok_and(|t| store(&t))
}

/// The file's bytes, if it is a plain file of a sane size. A pipe or a device is opened without
/// waiting on it, then refused.
fn read(path: &Path) -> Result<Vec<u8>, String> {
    use std::os::unix::fs::OpenOptionsExt;
    let words = |e: std::io::Error| format!("it can't be read: {e}");
    let file = std::fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NONBLOCK)
        .open(path)
        .map_err(words)?;
    let meta = file.metadata().map_err(words)?;
    if !meta.is_file() {
        return Err("that is not a file".into());
    }
    let mut bytes = Vec::new();
    file.take(MOST_BYTES + 1).read_to_end(&mut bytes).map_err(words)?;
    if bytes.len() as u64 > MOST_BYTES {
        return Err("the file is larger than 64 MB".into());
    }
    Ok(bytes)
}

/// Reads a picture, upright, at most [`WORK`] wide and high.
pub fn load(path: &Path) -> Result<RgbaImage, String> {
    let bytes = read(path)?;
    let words = |e: ::image::ImageError| match e {
        ::image::ImageError::Limits(_) => "the picture is too large".to_owned(),
        _ => "it is not a picture this page can read (png, jpeg, gif, webp, bmp)".to_owned(),
    };
    let mut reader = ImageReader::new(std::io::Cursor::new(bytes))
        .with_guessed_format()
        .map_err(|e| e.to_string())?;
    let mut limits = ::image::Limits::default();
    limits.max_image_width = Some(MOST_SIDE);
    limits.max_image_height = Some(MOST_SIDE);
    limits.max_alloc = Some(MOST_MEMORY);
    reader.limits(limits);
    let mut decoder = reader.into_decoder().map_err(words)?;
    // the limits leave out the picture itself
    if decoder.total_bytes() > MOST_MEMORY {
        return Err("the picture is too large".into());
    }
    // photos say which way is up instead of being turned
    let turn = decoder
        .orientation()
        .unwrap_or(::image::metadata::Orientation::NoTransforms);
    let mut img = DynamicImage::from_decoder(decoder).map_err(words)?;
    if img.width() == 0 || img.height() == 0 {
        return Err("the picture is empty".into());
    }
    // small first: turning makes a second copy
    if img.width() > WORK || img.height() > WORK {
        img = img.thumbnail(WORK, WORK);
    }
    img.apply_orientation(turn);
    Ok(img.into_rgba8())
}

/// The square that is cut out, in the picture's pixels.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Crop {
    pub x: u32,
    pub y: u32,
    pub side: u32,
    w: u32,
    h: u32,
}

impl Crop {
    /// The largest square, in the middle.
    pub fn new(w: u32, h: u32) -> Crop {
        let side = w.min(h);
        Crop {
            x: (w - side) / 2,
            y: (h - side) / 2,
            side,
            w,
            h,
        }
    }

    /// One step left/right and up/down, inside the picture.
    pub fn go(&mut self, dx: i32, dy: i32) {
        let step = (self.side / 16).max(1) as i32;
        self.place(
            i64::from(self.x) + i64::from(dx * step),
            i64::from(self.y) + i64::from(dy * step),
        );
    }

    /// One step larger (1) or smaller (-1), around the same middle.
    pub fn resize(&mut self, by: i32) {
        let most = self.w.min(self.h);
        let least = most.min(32);
        let step = (self.side / 12).max(1);
        let side = match by.signum() {
            1 => self.side + step,
            -1 => self.side.saturating_sub(step),
            _ => return,
        }
        .clamp(least, most);
        let half = (i64::from(self.side) - i64::from(side)) / 2;
        let (x, y) = (i64::from(self.x) + half, i64::from(self.y) + half);
        self.side = side;
        self.place(x, y);
    }

    fn place(&mut self, x: i64, y: i64) {
        self.x = x.clamp(0, i64::from(self.w - self.side)) as u32;
        self.y = y.clamp(0, i64::from(self.h - self.side)) as u32;
    }
}

/// The square itself, at most [`SIDE`] wide.
pub fn cut(img: &RgbaImage, crop: Crop) -> RgbaImage {
    let square = imageops::crop_imm(img, crop.x, crop.y, crop.side, crop.side).to_image();
    if crop.side > SIDE {
        imageops::thumbnail(&square, SIDE, SIDE)
    } else {
        square
    }
}

/// A picture as the shell draws it: `size` pixels square, dithered to haiiro in art pixels of
/// two (one, when it is too small for that).
pub fn shown(img: &RgbaImage, size: u32) -> RgbaImage {
    let small = imageops::resize(img, size, size, imageops::FilterType::Triangle);
    crate::services::games::art::dither_haiiro(&small, if size >= 40 { 2 } else { 1 })
}

/// The box the whole picture fits in while its square is picked.
const PANE: (u32, u32) = (200, 150);

/// The whole picture, dithered, at most [`PANE`] large.
pub fn small(img: &RgbaImage) -> RgbaImage {
    let (w, h) = img.dimensions();
    let by = (f64::from(PANE.0) / f64::from(w)).min(f64::from(PANE.1) / f64::from(h));
    let fit = |side: u32| ((f64::from(side) * by).round() as u32).max(1);
    let small = imageops::resize(img, fit(w), fit(h), imageops::FilterType::Triangle);
    crate::services::games::art::dither_haiiro(&small, 2)
}

/// [`small`] with the square on it: a rose outline, and what is outside it in the dark.
pub fn pane(small: &RgbaImage, crop: Crop) -> RgbaImage {
    let by = f64::from(small.width()) / f64::from(crop.w);
    let at = |v: u32| (f64::from(v) * by).round() as u32;
    let (w, h) = small.dimensions();
    let (x0, y0) = (at(crop.x).min(w - 1), at(crop.y).min(h - 1));
    let (x1, y1) = (
        at(crop.x + crop.side).clamp(x0 + 1, w),
        at(crop.y + crop.side).clamp(y0 + 1, h),
    );
    let rgb = |hex: u32| [(hex >> 16) as u8, (hex >> 8) as u8, hex as u8];
    let (rose, dark) = (rgb(palette::ROSE), rgb(palette::BASE));
    RgbaImage::from_fn(w, h, |x, y| {
        let p = small.get_pixel(x, y).0;
        let inside = (x0..x1).contains(&x) && (y0..y1).contains(&y);
        let edge = x < x0 + 2 || y < y0 + 2 || x + 2 >= x1 || y + 2 >= y1;
        let c = match (inside, edge) {
            (true, true) => rose,
            (true, false) => [p[0], p[1], p[2]],
            // a checker of the ground, as every veil in the shell
            _ if (x / 2 + y / 2) % 2 == 0 => dark,
            _ => [p[0], p[1], p[2]],
        };
        ::image::Rgba([c[0], c[1], c[2], 255])
    })
}

/// An image iced can draw.
pub fn handle(img: RgbaImage) -> Handle {
    let (w, h) = img.dimensions();
    Handle::from_rgba(w, h, img.into_raw())
}

/// Your picture as the shell draws it, `size` pixels square, for any panel that shows who you
/// are. `None` when there is none (draw the pine dither then). Reads and dithers the file, so
/// call it off the UI thread and keep the result.
pub fn portrait(home: &Path, size: u32) -> Option<Handle> {
    load(&find(home)?.path)
        .inspect_err(|e| tracing::warn!("your picture: {e}"))
        .ok()
        .map(|img| handle(shown(&img, size)))
}

/// Why a picture that Home Manager put there stays.
pub const NIX_OWNS: &str = "your picture comes from your Nix config (home.file), change it there";

/// Saves the square as `~/.face`: written beside it and moved into place, readable by the login
/// screen.
pub fn save(home: &Path, img: &RgbaImage) -> Result<(), String> {
    use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
    let face = home.join(NAMES[0]);
    if from_nix(&face) {
        return Err(NIX_OWNS.into());
    }
    let tmp = home.join(format!(".face.{}.tmp", std::process::id()));
    let write = || -> std::io::Result<()> {
        // left over from a shell that died while writing
        let _ = std::fs::remove_file(&tmp);
        let mut file = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&tmp)?;
        img.write_to(&mut std::io::BufWriter::new(&mut file), ::image::ImageFormat::Png)
            .map_err(std::io::Error::other)?;
        file.set_permissions(std::fs::Permissions::from_mode(0o644))?;
        file.sync_all()?;
        std::fs::rename(&tmp, &face)
    };
    write().map_err(|e| {
        let _ = std::fs::remove_file(&tmp);
        format!("it was not saved: {e}")
    })
}

/// Takes the picture away.
pub fn remove(home: &Path) -> Result<(), String> {
    let all = NAMES.map(|n| home.join(n));
    if all.iter().any(|p| from_nix(p)) {
        return Err(NIX_OWNS.into());
    }
    for p in all {
        match std::fs::remove_file(&p) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => {
                return Err(format!("it was not removed: {e}"));
            }
            _ => {}
        }
    }
    Ok(())
}

const PORTAL: &str = "org.freedesktop.portal.Desktop";
const REQUEST: &str = "org.freedesktop.portal.Request";

/// Asks for a picture with the desktop's own file chooser (the portal). `None`: the person
/// changed their mind. Dropping it closes the chooser, as its connection goes with it.
pub async fn choose() -> Result<Option<PathBuf>, String> {
    use futures::StreamExt;
    use std::sync::atomic::{AtomicU32, Ordering};
    use zbus::zvariant::{OwnedObjectPath, OwnedValue, Value};
    static N: AtomicU32 = AtomicU32::new(0);

    let words = |e: zbus::Error| {
        tracing::warn!("your picture: the file chooser: {e}");
        "the file chooser did not open".to_owned()
    };
    let conn = zbus::Connection::session().await.map_err(words)?;
    let token = format!("hecate_face_{}", N.fetch_add(1, Ordering::Relaxed));
    let me = conn
        .unique_name()
        .map(|n| n.trim_start_matches(':').replace('.', "_"))
        .unwrap_or_default();
    // listened to before asking: the answer may come before the call returns
    let path = format!("/org/freedesktop/portal/desktop/request/{me}/{token}");
    let rule = zbus::MatchRule::builder()
        .msg_type(zbus::message::Type::Signal)
        .interface(REQUEST)
        .and_then(|b| b.member("Response"))
        .and_then(|b| b.path(path))
        .map_err(words)?
        .build();
    let mut answers = zbus::MessageStream::for_match_rule(rule, &conn, Some(4))
        .await
        .map_err(words)?;
    let mut gone = gone(&conn, PORTAL).await.map_err(words)?;

    // 1: by MIME type
    let kinds: Vec<(u32, &str)> = ["image/png", "image/jpeg", "image/gif", "image/webp", "image/bmp"]
        .map(|mime| (1, mime))
        .to_vec();
    let options = std::collections::HashMap::from([
        ("handle_token", Value::from(token)),
        ("accept_label", Value::from("_Choose")),
        ("filters", Value::from(vec![("Pictures", kinds)])),
    ]);
    let _: OwnedObjectPath = conn
        .call_method(
            Some(PORTAL),
            "/org/freedesktop/portal/desktop",
            Some("org.freedesktop.portal.FileChooser"),
            "OpenFile",
            &("", "choose a picture", options),
        )
        .await
        .and_then(|m| m.body().deserialize())
        .map_err(words)?;
    let answer = tokio::select! {
        a = answers.next() => a,
        _ = gone.next() => None,
    };
    let Some(Ok(msg)) = answer else {
        return Err("the file chooser went away".into());
    };
    let (code, results): (u32, std::collections::HashMap<String, OwnedValue>) =
        msg.body().deserialize().map_err(words)?;
    match code {
        0 => {}
        1 => return Ok(None),
        _ => return Err("the file chooser did not open".into()),
    }
    let uris = results
        .get("uris")
        .and_then(|v| v.try_clone().ok())
        .and_then(|v| Vec::<String>::try_from(v).ok())
        .unwrap_or_default();
    let Some(path) = uris.first().and_then(|u| u.strip_prefix("file://")) else {
        return Err("the file chooser gave no file".into());
    };
    use std::os::unix::ffi::OsStringExt;
    let bytes: Vec<u8> = percent_encoding::percent_decode_str(path).collect();
    Ok(Some(std::ffi::OsString::from_vec(bytes).into()))
}

/// Says when the owner of a bus name goes away.
pub(super) async fn gone(
    conn: &zbus::Connection,
    name: &'static str,
) -> zbus::Result<impl futures::Stream<Item = ()> + Send + Unpin + use<>> {
    use futures::StreamExt;
    let bus = zbus::fdo::DBusProxy::new(conn).await?;
    let changes = bus.receive_name_owner_changed_with_args(&[(0, name)]).await?;
    Ok(changes
        .filter_map(|c| async move { c.args().ok()?.new_owner().is_none().then_some(()) })
        .boxed())
}

#[cfg(test)]
mod tests {
    use super::*;
    use ::image::Rgba;

    const RED: Rgba<u8> = Rgba([255, 0, 0, 255]);
    const BLUE: Rgba<u8> = Rgba([0, 0, 255, 255]);

    /// Left half red, right half blue.
    fn halves(w: u32, h: u32) -> RgbaImage {
        RgbaImage::from_fn(w, h, |x, _| if x < w / 2 { RED } else { BLUE })
    }

    fn home() -> tempfile::TempDir {
        tempfile::tempdir().unwrap()
    }

    #[test]
    fn a_saved_picture_is_found_and_reads_back() {
        let h = home();
        assert_eq!(find(h.path()), None);
        save(h.path(), &halves(64, 64)).unwrap();
        let f = find(h.path()).unwrap();
        assert_eq!((f.path.clone(), f.nix), (h.path().join(".face"), false));
        assert_eq!(load(&f.path).unwrap(), halves(64, 64));
        // nothing half-written stays behind
        assert_eq!(std::fs::read_dir(h.path()).unwrap().count(), 1);
    }

    #[test]
    fn the_login_screen_can_read_the_saved_file() {
        use std::os::unix::fs::PermissionsExt;
        let h = home();
        save(h.path(), &halves(8, 8)).unwrap();
        let mode = std::fs::metadata(h.path().join(".face"))
            .unwrap()
            .permissions()
            .mode();
        assert_eq!(mode & 0o777, 0o644);
    }

    #[test]
    fn a_picture_from_nix_is_neither_replaced_nor_removed() {
        let h = home();
        // dangling is enough: a link into the store is Nix's whether or not it resolves here
        std::os::unix::fs::symlink("/nix/store/x-home-manager-files/.face", h.path().join(".face")).unwrap();
        assert!(find(h.path()).unwrap().nix);
        assert!(save(h.path(), &halves(8, 8)).unwrap_err().contains("Nix"));
        assert!(remove(h.path()).unwrap_err().contains("Nix"));
        assert!(h.path().join(".face").is_symlink());
    }

    #[test]
    fn saving_over_your_own_link_leaves_what_it_points_at() {
        let h = home();
        let other = h.path().join("cat.png");
        halves(8, 8).save(&other).unwrap();
        let before = std::fs::read(&other).unwrap();
        std::os::unix::fs::symlink(&other, h.path().join(".face")).unwrap();
        save(h.path(), &halves(16, 16)).unwrap();
        assert_eq!(std::fs::read(&other).unwrap(), before);
        assert!(!h.path().join(".face").is_symlink());
    }

    #[test]
    fn removing_takes_both_names() {
        let h = home();
        save(h.path(), &halves(8, 8)).unwrap();
        std::os::unix::fs::symlink(".face", h.path().join(".face.icon")).unwrap();
        remove(h.path()).unwrap();
        assert_eq!(find(h.path()), None);
        remove(h.path()).unwrap();
    }

    #[test]
    fn what_is_not_a_picture_is_refused_with_words() {
        let h = home();
        let text = h.path().join("a.png");
        std::fs::write(&text, "not a picture").unwrap();
        assert!(load(&text).is_err());
        assert!(load(h.path()).is_err(), "a folder");
        let fifo = h.path().join("fifo");
        let c = std::ffi::CString::new(fifo.to_str().unwrap()).unwrap();
        // SAFETY: a valid path.
        assert_eq!(unsafe { libc::mkfifo(c.as_ptr(), 0o600) }, 0);
        // would block for ever if it were opened plainly
        assert!(load(&fifo).is_err(), "a pipe");
        assert!(load(Path::new("/dev/zero")).is_err(), "a device");
    }

    /// A PNG that says it is 60000 x 60000: read from its header, before any memory is taken.
    #[test]
    fn a_picture_larger_than_memory_is_refused() {
        let h = home();
        let p = h.path().join("huge.png");
        let mut out = std::fs::File::create(&p).unwrap();
        let mut e = png::Encoder::new(&mut out, 60_000, 60_000);
        e.set_color(png::ColorType::Rgba);
        drop(e.write_header().unwrap());
        assert!(load(&p).is_err());
    }

    #[test]
    fn a_large_picture_is_shrunk_when_read() {
        let h = home();
        let p = h.path().join("wide.png");
        halves(4096, 16).save(&p).unwrap();
        assert_eq!(load(&p).unwrap().dimensions(), (1024, 4));
    }

    #[test]
    fn the_square_starts_in_the_middle_as_large_as_it_can() {
        let c = Crop::new(300, 100);
        assert_eq!((c.x, c.y, c.side), (100, 0, 100));
        let c = Crop::new(100, 300);
        assert_eq!((c.x, c.y, c.side), (0, 100, 100));
    }

    #[test]
    fn the_square_never_leaves_the_picture() {
        let mut c = Crop::new(300, 200);
        for (dx, dy, by) in [
            (-1, 0, 0),
            (0, 0, -1),
            (0, 1, 0),
            (0, 0, 1),
            (1, 0, 0),
            (0, -1, -1),
            (1, 1, 1),
        ] {
            for _ in 0..80 {
                c.go(dx, dy);
                c.resize(by);
                assert!(c.side > 0 && c.x + c.side <= 300 && c.y + c.side <= 200, "{c:?}");
            }
        }
        // all the way in one direction reaches the edge
        for _ in 0..100 {
            c.go(1, 1);
        }
        assert_eq!((c.x + c.side, c.y + c.side), (300, 200));
        // a picture of one pixel has one square
        let mut c = Crop::new(1, 1);
        c.resize(-1);
        c.go(1, 1);
        assert_eq!((c.x, c.y, c.side), (0, 0, 1));
    }

    #[test]
    fn a_smaller_square_keeps_its_middle() {
        let mut c = Crop::new(200, 200);
        c.resize(-1);
        assert!(c.side < 200);
        assert!((c.x + c.side / 2).abs_diff(100) <= 1, "{c:?}");
    }

    #[test]
    fn the_cut_is_the_square_that_was_picked() {
        let img = halves(200, 100);
        let mut c = Crop::new(200, 100);
        for _ in 0..100 {
            c.go(1, 0);
        }
        let out = cut(&img, c);
        assert_eq!(out.dimensions(), (100, 100));
        assert!(out.pixels().all(|p| *p == BLUE));
        assert_eq!(
            cut(&halves(2000, 2000), Crop::new(2000, 2000)).dimensions(),
            (SIDE, SIDE)
        );
    }

    #[test]
    fn the_pane_marks_the_square_where_it_is() {
        let img = halves(400, 200);
        let small = small(&img);
        assert_eq!(small.dimensions(), (200, 100));
        let mut c = Crop::new(400, 200);
        for _ in 0..100 {
            c.go(1, 0);
        }
        let pane = pane(&small, c);
        let rose = |x, y| {
            let p = pane.get_pixel(x, y);
            (u32::from(p[0]) << 16 | u32::from(p[1]) << 8 | u32::from(p[2])) == palette::ROSE
        };
        // the right half: its four corners and nothing left of it
        assert!(rose(100, 0) && rose(199, 0) && rose(100, 99) && rose(199, 99));
        assert!((0..98).all(|x| !rose(x, 50)));
        assert!(!rose(150, 50));
    }

    #[test]
    fn a_shown_picture_has_only_haiiro_colours() {
        let img = RgbaImage::from_fn(90, 90, |x, y| Rgba([(x * 2) as u8, (y * 2) as u8, 90, 255]));
        for size in [24, 48, 96] {
            let s = shown(&img, size);
            assert_eq!(s.dimensions(), (size, size));
            assert!(s.pixels().all(|p| {
                let hex = u32::from(p[0]) << 16 | u32::from(p[1]) << 8 | u32::from(p[2]);
                p[3] == 255 && palette::ALL.iter().any(|(_, c)| *c == hex)
            }));
        }
    }

    /// The portal: a stand-in answers the call as Crossroads does, by a signal on the request.
    #[test]
    fn the_file_chooser_gives_the_file_or_nothing() {
        use crate::services::testing;
        let Some(bus) = testing::bus() else { return };
        crate::services::hub::runtime().block_on(async {
            let portal = testing::client(bus).await;
            portal
                .object_server()
                .at("/org/freedesktop/portal/desktop", FakePortal::default())
                .await
                .unwrap();
            portal
                .request_name("org.freedesktop.portal.Desktop")
                .await
                .unwrap();
            assert_eq!(choose().await, Ok(Some(PathBuf::from("/tmp/a cat.png"))));
            assert_eq!(choose().await, Ok(None), "cancelled");
            assert!(choose().await.is_err(), "the chooser broke");
            portal
                .release_name("org.freedesktop.portal.Desktop")
                .await
                .unwrap();
            assert!(choose().await.is_err(), "no portal");
        });
    }

    #[derive(Default)]
    struct FakePortal {
        asked: u32,
    }

    #[zbus::interface(name = "org.freedesktop.portal.FileChooser")]
    impl FakePortal {
        async fn open_file(
            &mut self,
            _parent: &str,
            _title: &str,
            options: std::collections::HashMap<String, zbus::zvariant::OwnedValue>,
            #[zbus(connection)] conn: &zbus::Connection,
            #[zbus(header)] header: zbus::message::Header<'_>,
        ) -> zbus::zvariant::OwnedObjectPath {
            use zbus::zvariant::Value;
            let sender = header.sender().unwrap().trim_start_matches(':').replace('.', "_");
            let token = <&str>::try_from(&options["handle_token"]).unwrap();
            let path = format!("/org/freedesktop/portal/desktop/request/{sender}/{token}");
            let path = zbus::zvariant::OwnedObjectPath::try_from(path).unwrap();
            self.asked += 1;
            let (code, uris) = match self.asked {
                1 => (0u32, vec!["file:///tmp/a%20cat.png"]),
                2 => (1, vec![]),
                _ => (2, vec![]),
            };
            // before the reply, as a quick portal may
            conn.emit_signal(
                header.sender().cloned(),
                &path,
                "org.freedesktop.portal.Request",
                "Response",
                &(
                    code,
                    std::collections::HashMap::from([("uris", Value::from(uris))]),
                ),
            )
            .await
            .unwrap();
            path
        }
    }

    /// Each side is allowed and the two together are 2 GiB. The header is all that is read of it.
    #[test]
    fn a_picture_that_fills_the_memory_is_refused_by_its_header() {
        let h = home();
        let p = h.path().join("deep.png");
        let mut out = std::fs::File::create(&p).unwrap();
        let mut e = png::Encoder::new(&mut out, MOST_SIDE, MOST_SIDE);
        e.set_color(png::ColorType::Rgba);
        e.set_depth(png::BitDepth::Sixteen);
        let mut w = e.write_header().unwrap();
        w.write_chunk(png::chunk::IDAT, &[0x78, 0x9c]).unwrap();
        drop(w);
        assert_eq!(load(&p).unwrap_err(), "the picture is too large");
    }
}
