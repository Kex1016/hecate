//! Apple: AirPods through librepods, iCloud Drive through rclone, Cider (Apple Music)
//! through its local RPC server, iCloud Photos through icloudpd, and the calendars and their
//! contacts through `scripts/apple/dav.py` (`services/apple/*.qml`). The desktop widgets
//! (`panels/widgets/apple.rs`, `photos.rs`) draw them; the launcher searches the contacts; the
//! Claude cards (`panels/claude/cards.rs`) read the calendars and Cider's library.

pub mod airpods;
pub mod calendars;
pub mod cider;
pub mod contacts;
pub mod drive;
pub mod photos;
pub mod targets;

pub use airpods::AirPods;
pub use calendars::Calendars;
pub use cider::Cider;
pub use drive::Drive;
pub use photos::Photos;
