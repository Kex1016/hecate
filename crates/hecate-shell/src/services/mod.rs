//! Services: the parts of the shell that aren't drawn (D-Bus servers and clients, audio,
//! brightness, ...). N4 fills this in; a service that answers an old IPC target (`mpris`,
//! `brightness`, ...) does it as a [`crate::core::panel::Panel`] with no surfaces.

pub mod images;
