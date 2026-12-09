//! Apple: AirPods through librepods, iCloud Drive through rclone, and Cider (Apple Music)
//! through its local RPC server (`services/apple/*.qml`). The panels that draw them are the
//! desktop widgets (`panels/widgets/apple.rs`).
//!
//! Not here: the calendars, contacts and photos services (the next-event widget reads the
//! file the QML calendar service writes, and the photo wallpaper stays QML), and Cider's
//! library, search and play-items calls (the launcher's `?` cards, `appleCards`, are not
//! ported).

pub mod airpods;
pub mod cider;
pub mod drive;
pub mod photos;
pub mod targets;

pub use airpods::AirPods;
pub use cider::Cider;
pub use drive::Drive;
pub use photos::Photos;
