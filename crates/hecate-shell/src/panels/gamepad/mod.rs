//! Gamepad mode's own overlays (plan parts 6 to 10): the controller home with the games page
//! ([`home`]), the square menu ([`square`]) and the shell button with, over a game, the shell
//! menu ([`menu`]).

pub mod bus;
pub mod home;
pub mod menu;
pub mod square;

/// Whether the pad must not drive the shell now: the session locks or is locked, or a question is
/// up that the pad must not answer for ([`crate::services::gamepad::block`]).
pub fn shut(ctx: &crate::core::panel::Ctx) -> bool {
    ctx.locking || blocked()
}

#[cfg(not(test))]
fn blocked() -> bool {
    crate::services::gamepad::blocked()
}

// The service's blockers are the process's, and other panels' tests set them: these tests have
// their own.
#[cfg(test)]
thread_local!(pub static TEST_BLOCKED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) });

#[cfg(test)]
fn blocked() -> bool {
    TEST_BLOCKED.get()
}
