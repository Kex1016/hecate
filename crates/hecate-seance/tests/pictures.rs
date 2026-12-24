//! Pictures over kitty's protocol. The decoder for PNG files is set once for a whole process and
//! before anything else of the library is used, hence a test program of its own with one test.

use std::sync::atomic::{AtomicUsize, Ordering};

use hecate_seance::vt::{
    RenderState, Terminal,
    alloc::Allocator,
    effect,
    render::ImageIterator,
    sys::{self, DecodePng, DecodedImage, RustPngDecoder},
};

/// A PNG of one red pixel.
const PIXEL: &str =
    "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR4nGP4z8DwHwAFAAH/iZk9HQAAAABJRU5ErkJggg==";
/// The first bytes of a PNG that says it is 32768 by 32768: 4 GiB once unpacked.
const BOMB: &str = "iVBORw0KGgoAAAANSUhEUgAAgAAAAIAACAYAAADEfKN/";

/// The library's own decoder, counting how often it is asked.
struct Counting;
static ASKED: AtomicUsize = AtomicUsize::new(0);

impl DecodePng for Counting {
    fn decode_png<'a>(&self, alloc: &'a Allocator<'_>, data: &[u8]) -> Option<DecodedImage<'a>> {
        ASKED.fetch_add(1, Ordering::Relaxed);
        RustPngDecoder::new().decode_png(alloc, data)
    }
}

#[derive(Default)]
struct Out(Vec<u8>);

impl effect::OnPtyWrite for Out {
    fn on_pty_write<'t>(&mut self, _: &'t Terminal<'_>, data: &'t [u8]) {
        self.0.extend_from_slice(data);
    }
}

#[test]
fn pictures_are_kept_within_their_limit() {
    sys::PNG_DECODER.install(&Counting).unwrap();
    let mut term = Terminal::new(20, 5).unwrap();
    term.resize(20, 5, 8, 16).unwrap();
    term.register_effects(Out::default())
        .unwrap()
        .with_on_pty_write()
        .unwrap();
    let send = |term: &mut Terminal<'static>, control: &str, data: &str| {
        term.vt_write(format!("\x1b_G{control};{data}\x1b\\").as_bytes());
        let out = &mut term.effect_handler_mut::<Out>().unwrap().0;
        String::from_utf8(std::mem::take(out)).unwrap()
    };

    // A program can't have files or shared memory read for it unless Seance says so.
    assert!(!term.is_kitty_image_from_file_allowed().unwrap());
    assert!(!term.is_kitty_image_from_shared_mem_allowed().unwrap());
    assert_eq!(term.kitty_image_temp_file_dir().unwrap(), None);

    // Shown over 4 by 2 cells.
    assert!(send(&mut term, "a=T,f=100,i=7,c=4,r=2", PIXEL).contains("i=7;OK"));
    assert_eq!(ASKED.load(Ordering::Relaxed), 1);
    let mut state = RenderState::new().unwrap();
    let mut images = ImageIterator::new().unwrap();
    let frame = state.update(&term).unwrap();
    let mut images = images.update(&frame).unwrap();
    let shown = images.next().unwrap();
    assert_eq!(shown.image_id().unwrap(), 7);
    assert_eq!(
        (shown.pixel_width().unwrap(), shown.pixel_height().unwrap()),
        (32, 32)
    );
    assert!(images.next().is_none());
    let store = term.kitty_graphics().unwrap();
    let image = store.image(7).unwrap();
    assert_eq!(image.data().unwrap().unwrap().len(), 4);

    // Too large for the limit by its own word: refused before anything is unpacked.
    let reply = send(&mut term, "a=t,f=100,i=8", BOMB);
    assert!(reply.contains("i=8;") && !reply.contains("OK"), "{reply:?}");
    assert_eq!(ASKED.load(Ordering::Relaxed), 1);
}
