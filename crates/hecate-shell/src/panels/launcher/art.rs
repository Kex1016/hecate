//! The pictures on the cards that are not an app's icon, drawn a letter an ink like the window
//! list's.

use crate::panels::windows::icons::{Art, art};

/// The picture for the file at `path`, by what its name ends in.
pub fn file(path: &str) -> &'static Art {
    let name = path.rsplit('/').next().unwrap_or(path);
    let ext = name.rsplit_once('.').map_or("", |(_, e)| e).to_lowercase();
    match &*ext {
        "md" | "txt" | "log" | "rst" | "org" | "tex" => &TEXT,
        "odt" | "doc" | "docx" | "rtf" | "ods" | "xls" | "xlsx" | "csv" | "odp" | "ppt" | "pptx" | "epub" => {
            &DOCUMENT
        }
        "pdf" | "ps" | "djvu" => &PDF,
        "rs" | "nix" | "py" | "js" | "ts" | "tsx" | "jsx" | "c" | "h" | "cpp" | "hpp" | "go" | "java"
        | "kt" | "sh" | "nu" | "lua" | "html" | "css" | "qml" | "rb" | "zig" | "patch" | "diff" => &CODE,
        "toml" | "json" | "yaml" | "yml" | "ini" | "conf" | "cfg" | "xml" | "kdl" | "lock" => &CONFIG,
        "png" | "jpg" | "jpeg" | "gif" | "webp" | "avif" | "svg" | "bmp" | "ico" | "jxl" | "heic" | "kra"
        | "xcf" => &IMAGE,
        "mp4" | "mkv" | "webm" | "mov" | "avi" | "m4v" => &VIDEO,
        "mp3" | "flac" | "ogg" | "opus" | "wav" | "m4a" | "aac" => &AUDIO,
        "zip" | "tar" | "gz" | "xz" | "zst" | "bz2" | "7z" | "rar" | "iso" | "jar" => &ARCHIVE,
        _ => &OTHER,
    }
}

pub const SEANCE: &Art = &art::SEANCE;
pub const WEB: &Art = &art::WEB;

#[rustfmt::skip]
pub const FOLDER: Art = [
    "................",
    "................",
    ".ttttt..........",
    ".t...ttttttttt..",
    ".t...........t..",
    ".ttttttttttttt..",
    ".tgggggggggggt..",
    ".tgggggggggggt..",
    ".tgggggggggggt..",
    ".tgggggggggggt..",
    ".tgggggggggggt..",
    ".tgggggggggggt..",
    ".ttttttttttttt..",
    "................",
    "................",
    "................",
];
#[rustfmt::skip]
pub const GEAR: Art = [
    "................",
    "......tttt......",
    "..tt..t..t..tt..",
    "..t.ttt..ttt.t..",
    "..tt........tt..",
    "...t..tttt..t...",
    ".ttt.t....t.ttt.",
    ".t...t.mm.t...t.",
    ".t...t.mm.t...t.",
    ".ttt.t....t.ttt.",
    "...t..tttt..t...",
    "..tt........tt..",
    "..t.ttt..ttt.t..",
    "..tt..t..t..tt..",
    "......tttt......",
    "................",
];
#[rustfmt::skip]
const TEXT: Art = [
    "................",
    "...ttttttt......",
    "...t.....tt.....",
    "...t.....t.t....",
    "...t.....tttt...",
    "...t........t...",
    "...t.iiiii..t...",
    "...t........t...",
    "...t.iiiiii.t...",
    "...t........t...",
    "...t.iiii...t...",
    "...t........t...",
    "...t.iiiii..t...",
    "...tttttttttt...",
    "................",
    "................",
];
#[rustfmt::skip]
const DOCUMENT: Art = [
    "................",
    "...ttttttt......",
    "...t.....tt.....",
    "...t.....t.t....",
    "...t.....tttt...",
    "...t........t...",
    "...t.iiiiii.t...",
    "...t.iiiiii.t...",
    "...t........t...",
    "...t.mmmmmm.t...",
    "...t........t...",
    "...t.mmmmmm.t...",
    "...t.mmmm...t...",
    "...tttttttttt...",
    "................",
    "................",
];
#[rustfmt::skip]
const PDF: Art = [
    "................",
    "...ttttttt......",
    "...t.....tt.....",
    "...t.....t.t....",
    "...t.....tttt...",
    "...t........t...",
    "...t.mmmmmm.t...",
    "...t........t...",
    "...t.mmmm...t...",
    "...t.....iiit...",
    "...t....iiiii...",
    "...t....ii.ii...",
    "...t....iiiii...",
    "...ttttttiiit...",
    ".........i.i....",
    "................",
];
#[rustfmt::skip]
const CODE: Art = [
    "................",
    "...ttttttt......",
    "...t.....tt.....",
    "...t.....t.t....",
    "...t.....tttt...",
    "...t........t...",
    "...t...f..f.t...",
    "...t..f....ft...",
    "...t.f......f...",
    "...t..f....ft...",
    "...t...f..f.t...",
    "...t........t...",
    "...t..mmmm..t...",
    "...tttttttttt...",
    "................",
    "................",
];
#[rustfmt::skip]
const CONFIG: Art = [
    "................",
    "...ttttttt......",
    "...t.....tt.....",
    "...t.....t.t....",
    "...t.....tttt...",
    "...t.f..f..ft...",
    "...t..f.f.f.t...",
    "...t...fff..t...",
    "...t....f...t...",
    "...t....f...t...",
    "...t....f...t...",
    "...t....f...t...",
    "...t........t...",
    "...tttttttttt...",
    "................",
    "................",
];
#[rustfmt::skip]
const IMAGE: Art = [
    "................",
    "...ttttttt......",
    "...t.....tt.....",
    "...t.....t.t....",
    "...t.....tttt...",
    "...t........t...",
    "...t.....rr.t...",
    "...t.....rr.t...",
    "...t........t...",
    "...t..r.....t...",
    "...t.rrr..r.t...",
    "...trrrrrrrrt...",
    "...trrrrrrrrt...",
    "...tttttttttt...",
    "................",
    "................",
];
#[rustfmt::skip]
const VIDEO: Art = [
    "................",
    "...ttttttt......",
    "...t.....tt.....",
    "...t.....t.t....",
    "...t.....tttt...",
    "...t........t...",
    "...t..r.....t...",
    "...t..rr....t...",
    "...t..rrr...t...",
    "...t..rrrr..t...",
    "...t..rrr...t...",
    "...t..rr....t...",
    "...t..r.....t...",
    "...tttttttttt...",
    "................",
    "................",
];
#[rustfmt::skip]
const AUDIO: Art = [
    "................",
    "...ttttttt......",
    "...t.....tt.....",
    "...t.....t.t....",
    "...t.....tttt...",
    "...t........t...",
    "...t...rrrrrt...",
    "...t...r...rt...",
    "...t...r...rt...",
    "...t...r...rt...",
    "...t.rrr.rrrt...",
    "...t.rr..rr.t...",
    "...t........t...",
    "...tttttttttt...",
    "................",
    "................",
];
#[rustfmt::skip]
const ARCHIVE: Art = [
    "................",
    "...ttttttt......",
    "...t...g.tt.....",
    "...t....gt.t....",
    "...t...g.tttt...",
    "...t....g...t...",
    "...t...g....t...",
    "...t....g...t...",
    "...t..gggg..t...",
    "...t..g..g..t...",
    "...t..gggg..t...",
    "...t........t...",
    "...t........t...",
    "...tttttttttt...",
    "................",
    "................",
];
#[rustfmt::skip]
const OTHER: Art = [
    "................",
    "...ttttttt......",
    "...t.....tt.....",
    "...t.....t.t....",
    "...t.....tttt...",
    "...t........t...",
    "...t..mmmm..t...",
    "...t.m....m.t...",
    "...t.....m..t...",
    "...t....m...t...",
    "...t....m...t...",
    "...t........t...",
    "...t....m...t...",
    "...tttttttttt...",
    "................",
    "................",
];
#[rustfmt::skip]
pub const PERSON: Art = [
    "................",
    ".....tttttt.....",
    "....trrrrrrt....",
    "...trrrrrrrrt...",
    "...trrttttrrt...",
    "..trrt....trrt..",
    "..trt.t..t.trt..",
    "..trt......trt..",
    "..trrt....trrt..",
    "...tt.tttt.tt...",
    "......tttt......",
    "....ttrrrrtt....",
    "...trrrrrrrrt...",
    "..trrrtrrtrrrt..",
    "..trrtrrrrtrrt..",
    "................",
];
