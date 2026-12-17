//! The rows' file-type icons: 16x16 art from the portal icon set, one accent per family
//! (folders gold, text iris, code foam, media rose, programs love, drives pine). A symlink is
//! never a type: it is a badge on its target's icon, and a broken link is a dashed page.

#[rustfmt::skip]
#[allow(dead_code)] // the whole set is generated; places and drives (F2b) use the rest
mod art;

use haiiro_iced::draw::{self, Renderer};
use haiiro_iced::iced::{Color, Point, Rectangle, Size};
use haiiro_iced::tokens::Ink;

use hecate_satchel::core::archive;
use hecate_satchel::core::vfs::{Entry, Kind};

/// An icon's accent ink.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Accent {
    Gold,
    Iris,
    Foam,
    Rose,
    Love,
    Muted,
    Pine,
    Subtle,
}

impl Accent {
    pub fn ink(self) -> Ink {
        match self {
            Accent::Gold => Ink::Gold,
            Accent::Iris => Ink::Iris,
            Accent::Foam => Ink::Foam,
            Accent::Rose => Ink::Rose,
            Accent::Love => Ink::Love,
            Accent::Muted => Ink::Muted,
            Accent::Pine => Ink::Pine,
            Accent::Subtle => Ink::Subtle,
        }
    }
}

/// Which picture a row shows.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[allow(dead_code)] // drives, places and the UI pictures are for the goto panel and menus (F2b)
pub enum Icon {
    Folder,
    FolderOpen,
    Archive,
    DiskImage,
    Text,
    Document,
    Pdf,
    Code,
    Config,
    Image,
    Video,
    Audio,
    Executable,
    Unknown,
    DriveInternal,
    DriveUsb,
    DriveNetwork,
    DrivePhone,
    Trash,
    Locked,
    Tag,
    Git,
    /// UI icons for menus.
    Search,
    Copy,
    Paste,
    Settings,
    Eject,
    Link,
    Play,
}

type Art = (Accent, [&'static str; 16]);

impl Icon {
    fn art(self) -> &'static Art {
        match self {
            Icon::Folder => &art::FOLDER,
            Icon::FolderOpen => &art::FOLDER_OPEN,
            Icon::Archive => &art::ARCHIVE,
            Icon::DiskImage => &art::DISK_IMAGE,
            Icon::Text => &art::TEXT,
            Icon::Document => &art::DOCUMENT,
            Icon::Pdf => &art::PDF,
            Icon::Code => &art::CODE,
            Icon::Config => &art::CONFIG,
            Icon::Image => &art::IMAGE,
            Icon::Video => &art::VIDEO,
            Icon::Audio => &art::AUDIO,
            Icon::Executable => &art::EXECUTABLE,
            Icon::Unknown => &art::UNKNOWN,
            Icon::DriveInternal => &art::DRIVE_INTERNAL,
            Icon::DriveUsb => &art::DRIVE_USB,
            Icon::DriveNetwork => &art::DRIVE_NETWORK,
            Icon::DrivePhone => &art::DRIVE_PHONE,
            Icon::Trash => &art::TRASH,
            Icon::Locked => &art::LOCKED,
            Icon::Tag => &art::TAG,
            Icon::Git => &art::GIT,
            Icon::Search => &art::UI_SEARCH,
            Icon::Copy => &art::UI_COPY,
            Icon::Paste => &art::UI_PASTE,
            Icon::Settings => &art::UI_SETTINGS,
            Icon::Eject => &art::UI_EJECT,
            Icon::Link => &art::UI_LINK,
            Icon::Play => &art::UI_PLAY,
        }
    }
}

const CODE_EXT: &[&str] = &[
    "rs", "c", "h", "cc", "cpp", "hpp", "py", "js", "ts", "tsx", "jsx", "go", "java", "kt", "rb", "lua",
    "zig", "hs", "ml", "nix", "sh", "bash", "zsh", "fish", "nu", "pl", "php", "swift", "cs", "dart", "scala",
    "qml", "css", "scss", "html", "vue", "svelte", "sql", "el", "clj", "ex", "exs", "erl", "jl", "r", "m",
    "mm",
];
const CONFIG_EXT: &[&str] = &[
    "toml", "yaml", "yml", "json", "jsonc", "ini", "conf", "cfg", "desktop", "service", "lock", "xml", "env",
    "kdl", "ron",
];
const DOC_EXT: &[&str] = &[
    "odt", "ods", "odp", "doc", "docx", "xls", "xlsx", "ppt", "pptx", "rtf", "epub", "md", "org", "rst",
    "tex",
];

/// The icon for an entry of type `mime`. For a symlink, `mime` is its target's.
pub fn for_entry(entry: &Entry, mime: &str) -> Icon {
    let kind = if entry.kind == Kind::Symlink {
        entry.target_kind.unwrap_or(Kind::Unknown)
    } else {
        entry.kind
    };
    match kind {
        Kind::Dir => return Icon::Folder,
        Kind::BlockDevice => return Icon::DriveInternal,
        Kind::CharDevice | Kind::Fifo | Kind::Socket | Kind::Unknown => return Icon::Unknown,
        _ => {}
    }
    let name = entry.name.to_string_lossy().to_ascii_lowercase();
    let ext = name.rsplit_once('.').map(|(_, e)| e).unwrap_or("");
    if entry.mode & 0o111 != 0
        && (mime.contains("executable") || mime.ends_with("script") || mime == "application/x-sharedlib")
    {
        return Icon::Executable;
    }
    if archive::is_archive_name(&entry.name) || archive::is_archive_mime(mime) {
        return Icon::Archive;
    }
    if mime == "application/x-cd-image" || matches!(ext, "iso" | "img" | "qcow2" | "vdi" | "vmdk") {
        return Icon::DiskImage;
    }
    if mime == "application/pdf" {
        return Icon::Pdf;
    }
    if mime.starts_with("image/") {
        return Icon::Image;
    }
    if mime.starts_with("video/") {
        return Icon::Video;
    }
    if mime.starts_with("audio/") {
        return Icon::Audio;
    }
    if CONFIG_EXT.contains(&ext) {
        return Icon::Config;
    }
    if CODE_EXT.contains(&ext) || mime.starts_with("text/x-") || mime == "application/javascript" {
        return Icon::Code;
    }
    if DOC_EXT.contains(&ext) || mime.starts_with("application/vnd.oasis") || mime.contains("officedocument")
    {
        return Icon::Document;
    }
    if mime.starts_with("text/") || mime == "application/x-zerosize" {
        return Icon::Text;
    }
    Icon::Unknown
}

/// How a link is drawn on top of the icon.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Badge {
    None,
    Link,
    Broken,
}

fn ink_of(ch: char, accent: Accent, dim: bool) -> Option<Color> {
    let ink = match ch {
        '#' => Ink::Text,
        'a' => accent.ink(),
        'm' => Ink::Muted,
        'w' => Ink::Text,
        'l' => Ink::Love,
        _ => return None,
    };
    let c = ink.color();
    Some(if dim {
        haiiro_iced::tokens::alpha(c, 0.55)
    } else {
        c
    })
}

fn paint_rows(r: &mut Renderer, rows: &[&str], accent: Accent, at: Point, px: f32, dim: bool) {
    for (y, row) in rows.iter().enumerate() {
        let chars: Vec<char> = row.chars().collect();
        let mut x = 0;
        while x < chars.len() {
            let Some(c) = ink_of(chars[x], accent, dim) else {
                x += 1;
                continue;
            };
            let start = x;
            while x < chars.len() && chars[x] == chars[start] {
                x += 1;
            }
            draw::rect(
                r,
                Rectangle::new(
                    Point::new(at.x + start as f32 * px, at.y + y as f32 * px),
                    Size::new((x - start) as f32 * px, px),
                ),
                c,
            );
        }
    }
}

/// `icon` as 16x16 colours (`None` is clear), for pictures drawn outside iced (the drag icon).
pub fn pixels(icon: Icon) -> [[Option<Color>; 16]; 16] {
    let (accent, rows) = icon.art();
    let mut out = [[None; 16]; 16];
    for (y, row) in rows.iter().enumerate().take(16) {
        for (x, ch) in row.chars().enumerate().take(16) {
            out[y][x] = ink_of(ch, *accent, false);
        }
    }
    out
}

/// Paints `icon` with its top-left at `at`, one art pixel per `px` pixels (1 for a 16px row).
/// The link badge clears a one-pixel halo, as the icon set's `compose` does.
pub fn paint(r: &mut Renderer, icon: Icon, badge: Badge, at: Point, px: f32, dim: bool) {
    if badge == Badge::Broken {
        paint_rows(r, &art::BROKEN_PAGE, Accent::Muted, at, px, dim);
        paint_badge(r, art::BADGE_BROKEN, at, px, dim);
        return;
    }
    let (accent, rows) = icon.art();
    if badge == Badge::None {
        paint_rows(r, rows, *accent, at, px, dim);
        return;
    }
    let mut grid: Vec<Vec<char>> = rows.iter().map(|r| r.chars().collect()).collect();
    let badge_rows = art::BADGE_LINK;
    let oy = 16 - badge_rows.len() - 1;
    let pts: Vec<(usize, usize)> = badge_rows
        .iter()
        .enumerate()
        .flat_map(|(y, row)| {
            row.chars()
                .enumerate()
                .filter(|(_, c)| *c != '.')
                .map(move |(x, _)| (x, y + oy))
        })
        .collect();
    for &(x, y) in &pts {
        for dy in -1i32..=1 {
            for dx in -1i32..=1 {
                let (nx, ny) = (x as i32 + dx, y as i32 + dy);
                if (0..16).contains(&nx) && (0..16).contains(&ny) {
                    grid[ny as usize][nx as usize] = '.';
                }
            }
        }
    }
    for &(x, y) in &pts {
        grid[y][x] = 'w';
    }
    let owned: Vec<String> = grid.into_iter().map(|r| r.into_iter().collect()).collect();
    let refs: Vec<&str> = owned.iter().map(String::as_str).collect();
    paint_rows(r, &refs, *accent, at, px, dim);
}

fn paint_badge(r: &mut Renderer, rows: &[&str], at: Point, px: f32, dim: bool) {
    let oy = 16 - rows.len() - 1;
    let shifted = Point::new(at.x, at.y + oy as f32 * px);
    paint_rows(r, rows, Accent::Love, shifted, px, dim);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_icon_is_sixteen_square() {
        for icon in [
            Icon::Folder,
            Icon::Archive,
            Icon::Text,
            Icon::Pdf,
            Icon::Code,
            Icon::Config,
            Icon::Image,
            Icon::Video,
            Icon::Audio,
            Icon::Executable,
            Icon::Unknown,
            Icon::DriveUsb,
            Icon::Trash,
            Icon::Search,
            Icon::Copy,
            Icon::Paste,
            Icon::Link,
        ] {
            let (_, rows) = icon.art();
            assert!(rows.iter().all(|r| r.chars().count() == 16), "{icon:?}");
        }
    }
}
