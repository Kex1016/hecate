//! Scry, the viewer (plan part 10d). This library is the **viewer widget** (task V2): one file
//! shown by the right path, embeddable in any iced app: Scry's own window (V3 builds the app on
//! it), Satchel's preview pane and the file chooser's preview.
//!
//! - stills are decoded by `hecate-preview` and drawn natively, with zoom, pan, quarter turns,
//!   flips, a background and the haiiro dither view;
//! - animated and HDR images, video and audio go to libmpv (`hecate-mpv`), and so do stills
//!   the native decoder can't read;
//! - [`Mode::Preview`] never starts mpv until [`Scry::play`]: a video shows a poster from the
//!   thumbnail cache, an audio file its cover and tags;
//! - [`Scry::info`] has the facts for an info pane ([`info::view`] draws them).
//!
//! ```ignore
//! let mut scry = Scry::new(Options::preview());
//! // once the window is open:   scry.attach(window_id).map(Message::Scry)
//! // on focus:                  scry.open(path).map(Message::Scry)
//! // on `p`:                    scry.play().map(Message::Scry)
//! // update:                    Message::Scry(m) => scry.update(m).map(Message::Scry)
//! // subscription:              scry.subscription().map(Message::Scry)
//! // view (window root):        hecate_scry::host(&[&scry], row![list, scry.view().map(Message::Scry)])
//! ```

pub mod widget;

pub use widget::{
    AudioMeta, Background, Draw, FontBackground, Info, Kind, Message, Meta, Mode, MpvView, Options, Pick,
    Playback, PosterFn, Scry, Section, Stream, dither, font, host, info, media, pick,
};
