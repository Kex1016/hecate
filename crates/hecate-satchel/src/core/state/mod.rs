//! What Satchel remembers between runs, under `$XDG_STATE_HOME/hecate-satchel/`.

mod atomic;

pub use atomic::write_atomic;
