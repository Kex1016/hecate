//! Services: the parts of the shell that aren't drawn. Each is a task on the services
//! runtime with one state value and a command channel ([`hub`]); panels read the state with
//! [`hub::watch`] and send commands through a [`hub::Handle`].
//!
//! A service that answers an old IPC target (`mpris`, `brightness`) does it as a
//! [`crate::core::panel::Panel`] with no surfaces ([`targets`]), switched on like any panel.

pub mod apple;
pub mod audio;
pub mod bluetooth;
pub mod brightness;
pub mod capture_helpers;
pub mod casts;
pub mod cava;
pub mod claude;
pub mod clipboard;
pub mod dbus;
pub mod gamepad;
pub mod games;
pub mod greeter_sync;
pub mod health;
pub mod hub;
pub mod idle;
pub mod images;
pub mod login;
pub mod mpris;
pub mod network;
pub mod notifications;
pub mod notify;
pub mod polkit;
pub mod privacy;
pub mod recorder;
pub mod reopen;
pub mod schedule;
pub mod sounds;
pub mod sunset;
pub mod targets;
pub mod tray;
pub mod udisks;
pub mod updates;
pub mod upower;
pub mod value;
pub mod vkbd;
pub mod wallpapers;

#[cfg(test)]
pub(crate) mod testing;

pub use hub::{Handle, Service, Status, watch};

// D-Bus interfaces run on zbus's own executor thread, not on the services runtime: anything
// in them that needs tokio (timers, blocking work, spawning) goes through `hub::runtime()`.
