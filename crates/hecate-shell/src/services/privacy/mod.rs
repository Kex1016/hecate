//! Who is using the microphone or the camera now, from PipeWire's graph. Empty until it is built: nothing runs.

use crate::config::schema::section;

section! {
    /// The microphone and camera dots (`captureDots`).
    pub struct Config {}
}
