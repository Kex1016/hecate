//! Satchel, hecate's file manager (plan: cakeos `docs/plans/hecate-portal.md`, part 8).
//!
//! `core` is the engine and the model: everything that touches the filesystem or decides what a
//! key does, with no drawing. The iced app sits on top of it.

pub mod core;
