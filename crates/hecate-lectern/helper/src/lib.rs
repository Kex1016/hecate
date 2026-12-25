//! The process that reads PDF files for `hecate-lectern-engine`.
//!
//! PDFium is a large C++ library with regular memory bugs, and its fixes reach us days or weeks
//! after Chrome has them. So everything here is written as if a file could take this process
//! over: [`sandbox`] gives away every right the process doesn't need before the first byte of a
//! document is read, and the engine takes nothing the process says on trust.
//!
//! - [`sandbox`]: no files but the opened one and the system's fonts, no network, no programs,
//!   limited memory
//! - `pdf`: PDFium, made safe to call; `form`: filling in, highlights and copies
//! - [`serve`]: the requests, one after the other

mod ffi;
mod form;
mod pdf;
pub mod sandbox;
pub mod serve;
