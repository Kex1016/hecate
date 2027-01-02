//! Seance, hecate's terminal.
//!
//! What a program prints is untrusted input, and reading it is the hard part of a terminal, so that
//! part isn't ours: [`vt`] is libghostty-vt, the core of Ghostty (`nix/libghostty-vt.nix`). It keeps
//! the screen and the scrollback, says what changed since the last frame, encodes keys, the mouse
//! and pastes, finds text and selects it, and holds the pictures programs send. It opens no window,
//! starts no program and draws nothing: those are Seance's, and [`widget`] is where they are.

pub use libghostty_vt as vt;

pub mod foot;
pub mod input;
pub mod suggest;
pub mod widget;
