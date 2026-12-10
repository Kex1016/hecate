//! Steam: library folders, app manifests, localconfig (last played, play time), non-Steam
//! shortcuts, and where each game's art is.
//!
//! Layout read (all optional, found at runtime):
//! - the root: `~/.local/share/Steam`, `~/.steam/steam` (a symlink to it, deduped by canonical
//!   path), and the Flatpak Steam's own copy;
//! - `steamapps/libraryfolders.vdf`: the extra library folders (`path` of each numbered entry);
//! - `<folder>/steamapps/appmanifest_<appid>.acf`: one installed game each;
//! - `userdata/<id>/config/localconfig.vdf`: last played and play time, merged over every user;
//! - `userdata/<id>/config/shortcuts.vdf`: non-Steam games (binary VDF);
//! - `userdata/<id>/config/grid/`: custom art, which wins over Steam's own;
//! - `appcache/librarycache/`: Steam's art, in the 2024 layout (a directory per app, files
//!   directly in it or in a hashed subfolder) and the older flat one (`<appid>_<name>.jpg`).

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

use super::vdf::{self, Value};
use super::{ArtFiles, Game, GameId, GameSource, Launch, Source};

/// Steam's own tools and runtimes, which are installed like games but are not any.
const TOOL_APPIDS: [u32; 5] = [228980, 1070560, 1391110, 1628350, 1493710];
const TOOL_NAME_PREFIXES: [&str; 2] = ["Proton", "Steam Linux Runtime"];

/// `StateFlags` bit 4: fully installed.
const FULLY_INSTALLED: u64 = 4;

/// The image types art may come as.
const IMAGE_EXTS: [&str; 4] = ["jpg", "jpeg", "png", "webp"];

/// Steam, as a game source.
pub struct SteamSource {
    /// Steam roots, deduped by canonical path.
    pub roots: Vec<PathBuf>,
}

impl SteamSource {
    /// The Steam installs under `home`.
    pub fn discover(home: &Path) -> SteamSource {
        let mut seen = HashSet::new();
        let roots = [
            home.join(".local/share/Steam"),
            home.join(".steam/steam"),
            home.join(".var/app/com.valvesoftware.Steam/.local/share/Steam"),
        ]
        .into_iter()
        .filter(|r| r.join("steamapps").is_dir() || r.join("userdata").is_dir())
        .filter(|r| seen.insert(std::fs::canonicalize(r).unwrap_or_else(|_| r.clone())))
        .collect();
        SteamSource { roots }
    }

    pub fn with_roots(roots: Vec<PathBuf>) -> SteamSource {
        SteamSource { roots }
    }
}

impl GameSource for SteamSource {
    fn name(&self) -> &'static str {
        "steam"
    }

    fn games(&self) -> Vec<Game> {
        let mut out = Vec::new();
        for root in &self.roots {
            out.extend(root_games(root));
        }
        out
    }

    fn watch_dirs(&self) -> Vec<PathBuf> {
        let mut dirs = Vec::new();
        for root in &self.roots {
            for lib in library_folders(root) {
                dirs.push(lib.join("steamapps"));
            }
            for user in userdata_dirs(root) {
                dirs.push(user.join("config"));
                dirs.push(user.join("config/grid"));
            }
        }
        dirs
    }
}

/// Every game of one Steam root.
fn root_games(root: &Path) -> Vec<Game> {
    let users = userdata_dirs(root);
    let stats = play_stats(&users);
    let grids: Vec<PathBuf> = users.iter().map(|u| u.join("config/grid")).collect();
    let cache = root.join("appcache/librarycache");
    let mut out = Vec::new();
    let mut seen = HashSet::new();

    for lib in library_folders(root) {
        for m in manifests(&lib.join("steamapps")) {
            if !seen.insert(m.appid) {
                continue;
            }
            let stat = stats.get(&m.appid).copied().unwrap_or_default();
            out.push(Game {
                id: GameId {
                    source: Source::Steam,
                    id: m.appid.to_string(),
                },
                title: m.name,
                last_played: stat.last_played.or(m.last_played).filter(|&t| t > 0),
                playtime: stat.playtime,
                installed: true,
                size_bytes: m.size,
                launch: Launch::Steam { appid: m.appid },
                art: art_files(&cache, &grids, m.appid),
            });
        }
    }

    let mut shortcut_ids = HashSet::new();
    for user in &users {
        for s in shortcuts(&user.join("config/shortcuts.vdf")) {
            if !shortcut_ids.insert(s.appid) {
                continue;
            }
            let mut art = art_files(&cache, &grids, s.appid);
            art.icon = s.icon.filter(|i| !i.is_empty());
            out.push(Game {
                id: GameId {
                    source: Source::SteamShortcut,
                    id: s.appid.to_string(),
                },
                title: s.name,
                last_played: s.last_played.filter(|&t| t > 0),
                playtime: None,
                installed: true,
                size_bytes: None,
                launch: Launch::SteamShortcut {
                    appid: s.appid,
                    gameid: shortcut_gameid(s.appid),
                },
                art,
            });
        }
    }
    out
}

/// The 64-bit id Steam's `rungameid` takes for a non-Steam shortcut.
pub fn shortcut_gameid(appid: u32) -> u64 {
    ((appid as u64) << 32) | 0x0200_0000
}

/// `root` itself plus the folders `libraryfolders.vdf` lists, deduped by canonical path, only
/// those that exist.
pub fn library_folders(root: &Path) -> Vec<PathBuf> {
    let mut found = vec![root.to_path_buf()];
    let file = root.join("steamapps/libraryfolders.vdf");
    if let Some(v) = std::fs::read_to_string(&file)
        .ok()
        .and_then(|t| vdf::parse_text(&t))
    {
        // the top key is `libraryfolders`; older Steams wrote `"1" "/path"` strings instead
        // of maps
        if let Some(folders) = v.get("libraryfolders") {
            for (_, entry) in folders.entries() {
                let path = match entry {
                    Value::Map(_) => entry.str_of("path"),
                    Value::Str(s) => Some(s.as_str()),
                    _ => None,
                };
                if let Some(p) = path.filter(|p| Path::new(p).is_absolute()) {
                    found.push(PathBuf::from(p));
                }
            }
        }
    }
    let mut seen = HashSet::new();
    found
        .into_iter()
        .filter(|p| p.join("steamapps").is_dir())
        .filter(|p| seen.insert(std::fs::canonicalize(p).unwrap_or_else(|_| p.clone())))
        .collect()
}

/// `userdata/<id>/` for each numeric id (`0` is Steam's anonymous placeholder), the one with the
/// newest `localconfig.vdf` first.
pub fn userdata_dirs(root: &Path) -> Vec<PathBuf> {
    let Ok(rd) = std::fs::read_dir(root.join("userdata")) else {
        return Vec::new();
    };
    let mut users: Vec<(std::time::SystemTime, PathBuf)> = rd
        .flatten()
        .filter(|e| {
            let n = e.file_name();
            let n = n.to_string_lossy();
            n != "0" && !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit())
        })
        .filter(|e| e.path().is_dir())
        .map(|e| {
            let p = e.path();
            let t = std::fs::metadata(p.join("config/localconfig.vdf"))
                .and_then(|m| m.modified())
                .unwrap_or(std::time::UNIX_EPOCH);
            (t, p)
        })
        .collect();
    users.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(&b.1)));
    users.into_iter().map(|(_, p)| p).collect()
}

/// One installed app.
#[derive(Debug, Clone, PartialEq)]
pub struct Manifest {
    pub appid: u32,
    pub name: String,
    pub size: Option<u64>,
    pub last_played: Option<u64>,
}

/// The fully installed, non-tool games of one `steamapps` directory, by appid.
pub fn manifests(steamapps: &Path) -> Vec<Manifest> {
    let Ok(rd) = std::fs::read_dir(steamapps) else {
        return Vec::new();
    };
    let mut files: Vec<PathBuf> = rd
        .flatten()
        .map(|e| e.path())
        .filter(|p| {
            p.file_name()
                .and_then(|n| n.to_str())
                .is_some_and(|n| n.starts_with("appmanifest_") && n.ends_with(".acf"))
        })
        .collect();
    files.sort();
    files
        .iter()
        .filter_map(|f| std::fs::read_to_string(f).ok())
        .filter_map(|t| manifest(&t))
        .collect()
}

/// A manifest's game, or `None` for a tool, an unfinished install or a broken file.
pub fn manifest(text: &str) -> Option<Manifest> {
    let v = vdf::parse_text(text)?;
    let state = v.get("AppState")?;
    let appid = u32::try_from(state.num_of("appid")?).ok()?;
    let name = state.str_of("name")?.trim().to_owned();
    if name.is_empty() || is_tool(appid, &name) {
        return None;
    }
    if state.num_of("StateFlags")? & FULLY_INSTALLED == 0 {
        return None;
    }
    Some(Manifest {
        appid,
        name,
        size: state.num_of("SizeOnDisk").filter(|&s| s > 0),
        last_played: state.num_of("LastPlayed"),
    })
}

/// Whether an app is one of Steam's own tools or runtimes.
pub fn is_tool(appid: u32, name: &str) -> bool {
    TOOL_APPIDS.contains(&appid) || TOOL_NAME_PREFIXES.iter().any(|p| name.starts_with(p))
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Stat {
    pub last_played: Option<u64>,
    /// Minutes.
    pub playtime: Option<u64>,
}

/// Last played and play time by appid, the newest of what every user's `localconfig.vdf` says.
pub fn play_stats(users: &[PathBuf]) -> HashMap<u32, Stat> {
    let mut out: HashMap<u32, Stat> = HashMap::new();
    for user in users {
        let Some(v) = std::fs::read_to_string(user.join("config/localconfig.vdf"))
            .ok()
            .and_then(|t| vdf::parse_text(&t))
        else {
            continue;
        };
        for (key, stats) in local_apps(&v) {
            let Ok(appid) = key.parse::<u32>() else {
                continue;
            };
            let e = out.entry(appid).or_default();
            let lp = stats.num_of("LastPlayed");
            let pt = stats.num_of("Playtime");
            e.last_played = e.last_played.max(lp);
            e.playtime = e.playtime.max(pt);
        }
    }
    out
}

/// The `apps` map of a localconfig (the key's case and its parent's vary between Steams).
fn local_apps(v: &Value) -> &[(String, Value)] {
    v.path(&["UserLocalConfigStore", "Software", "Valve", "Steam", "apps"])
        .map(Value::entries)
        .unwrap_or(&[])
}

/// A non-Steam shortcut.
#[derive(Debug, Clone, PartialEq)]
pub struct Shortcut {
    pub appid: u32,
    pub name: String,
    pub exe: String,
    pub launch_options: String,
    pub icon: Option<String>,
    pub last_played: Option<u64>,
    pub tags: Vec<String>,
}

/// The shortcuts in a `shortcuts.vdf`.
pub fn shortcuts(file: &Path) -> Vec<Shortcut> {
    std::fs::read(file)
        .ok()
        .map(|b| parse_shortcuts(&b))
        .unwrap_or_default()
}

pub fn parse_shortcuts(bytes: &[u8]) -> Vec<Shortcut> {
    let Some(v) = vdf::parse_binary(bytes) else {
        return Vec::new();
    };
    let Some(list) = v.get("shortcuts") else {
        return Vec::new();
    };
    list.entries()
        .iter()
        .filter_map(|(_, e)| {
            let name = e.str_of("AppName")?.trim().to_owned();
            if name.is_empty() {
                return None;
            }
            let exe = e.str_of("Exe").unwrap_or_default().to_owned();
            // Steam writes the id as an int32 and reads it unsigned; a file made by hand may
            // lack it, and Steam derives it from the name and exe then (its CRC); we cannot
            // launch what it would not know, so such an entry is left out
            let appid = u32::try_from(e.num_of("appid")?).ok()?;
            Some(Shortcut {
                appid,
                name,
                exe,
                launch_options: e.str_of("LaunchOptions").unwrap_or_default().to_owned(),
                icon: e.str_of("icon").map(str::to_owned),
                last_played: e.num_of("LastPlayTime"),
                tags: e
                    .get("tags")
                    .map(|t| {
                        t.entries()
                            .iter()
                            .filter_map(|(_, v)| v.as_str().map(str::to_owned))
                            .collect()
                    })
                    .unwrap_or_default(),
            })
        })
        .collect()
}

/// The art of one id. `grids` are the users' `config/grid` directories (newest user first),
/// `cache` is `appcache/librarycache`. Custom grid art wins over Steam's.
pub fn art_files(cache: &Path, grids: &[PathBuf], id: u32) -> ArtFiles {
    let id_s = id.to_string();
    let grid = |suffix: &str| {
        grids
            .iter()
            .find_map(|g| first_with_ext(g, &format!("{id_s}{suffix}")))
    };
    let lib = |names: &[&str]| library_cache_file(cache, id, names);
    ArtFiles {
        cover: grid("p").or_else(|| lib(&["library_600x900", "library_600x900_2x"])),
        hero: grid("_hero").or_else(|| lib(&["library_hero", "library_hero_2x"])),
        logo: grid("_logo").or_else(|| lib(&["logo", "logo_2x"])),
        header: grid("").or_else(|| lib(&["header", "header_2x"])),
        icon: None,
    }
}

/// `dir/<stem>.<ext>` for the first image extension that exists.
fn first_with_ext(dir: &Path, stem: &str) -> Option<PathBuf> {
    IMAGE_EXTS
        .iter()
        .map(|e| dir.join(format!("{stem}.{e}")))
        .find(|p| p.is_file())
}

/// A file from Steam's library cache by its stem (`header`...), in either layout: the new
/// `<appid>/` directory (the file in it, else in a subfolder of it), or the old flat
/// `<appid>_<stem>.<ext>`. The first name of `names` that exists wins.
fn library_cache_file(cache: &Path, id: u32, names: &[&str]) -> Option<PathBuf> {
    let app = cache.join(id.to_string());
    let mut subdirs: Option<Vec<PathBuf>> = None;
    for name in names {
        if let Some(p) = first_with_ext(&app, name) {
            return Some(p);
        }
        let subs = subdirs.get_or_insert_with(|| {
            let mut v: Vec<PathBuf> = std::fs::read_dir(&app)
                .map(|rd| rd.flatten().map(|e| e.path()).filter(|p| p.is_dir()).collect())
                .unwrap_or_default();
            v.sort();
            v
        });
        if let Some(p) = subs.iter().find_map(|d| first_with_ext(d, name)) {
            return Some(p);
        }
        if let Some(p) = first_with_ext(cache, &format!("{id}_{name}")) {
            return Some(p);
        }
    }
    None
}
