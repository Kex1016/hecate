//! Game art for the tiles: decoded and scaled off the UI thread to the tile size at whole
//! multiples, cached twice in `~/.cache/hecate/pad-art/` (the original and a haiiro copy,
//! ordered 4x4 Bayer to the Rosé Pine palette), keyed by source, id and the file's mtime.
//!
//! STUB (G4 in progress).

use super::Game;
use iced::widget::image::Handle;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ArtKind {
    /// The portrait tile.
    Cover,
    /// The wide band above the row.
    Hero,
}

/// One piece of art at one size: both copies, same pixel size.
#[derive(Debug, Clone)]
pub struct Art {
    pub original: Handle,
    pub dithered: Handle,
    pub width: u32,
    pub height: u32,
}

/// The art of `kind` for `game` at `w` x `h` (falls back: cover -> header -> generated tile;
/// hero -> None when the game has none). Runs on the services runtime.
pub async fn load(game: Game, kind: ArtKind, w: u32, h: u32) -> Option<Art> {
    let _ = (game, kind, w, h);
    todo!()
}
