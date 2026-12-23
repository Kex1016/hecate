//! The folders the helper may read fonts from: text without fonts of its own is drawn with the
//! system's, and without them it would go missing.

use std::collections::BTreeSet;
use std::env;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use fontconfig_parser::FontConfig;

/// How deep font folders are looked through, and how many entries in all, for links that lead
/// out of them.
const MAX_DEPTH: usize = 6;
const MAX_ENTRIES: usize = 20_000;
const STORE: &str = "/nix/store";

/// The system's font folders as fontconfig lists them, without links in their paths, and single
/// font files that links in them lead to. Looked up once: fonts installed later are found after
/// a restart.
pub(crate) fn folders() -> &'static [PathBuf] {
    static FOLDERS: OnceLock<Vec<PathBuf>> = OnceLock::new();
    FOLDERS.get_or_init(|| {
        let home = env::var_os("HOME").and_then(|h| PathBuf::from(h).canonicalize().ok());
        real_folders(configured(), Path::new(STORE), home.as_deref())
    })
}

fn configured() -> Vec<PathBuf> {
    let file = env::var_os("FONTCONFIG_FILE")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute());
    let mut config = FontConfig::default();
    if let Err(e) = config.merge_config(file.as_deref().unwrap_or(Path::new("/etc/fonts/fonts.conf"))) {
        tracing::warn!("reading the font settings: {e}");
    }
    // `~` and the XDG folders are already filled in
    config
        .dirs
        .into_iter()
        .map(|d| d.path)
        .filter(|p| p.is_absolute())
        .collect()
}

/// `folders` with every link followed, along with the folders that links inside them lead to:
/// a Nix profile is a tree of links into the store, and the helper may only open real paths.
///
/// Folders that hold much more than fonts are never listed: the store itself, the home folder, and
/// whatever they lie in.
fn real_folders(folders: Vec<PathBuf>, store: &Path, home: Option<&Path>) -> Vec<PathBuf> {
    let too_much = |p: &Path| store.starts_with(p) || home.is_some_and(|h| h.starts_with(p));
    let mut found = BTreeSet::new();
    let mut left = MAX_ENTRIES;
    let mut todo: Vec<(PathBuf, usize)> = folders.into_iter().map(|p| (p, 0)).collect();
    while let Some((path, depth)) = todo.pop() {
        let Ok(real) = path.canonicalize() else { continue };
        // a folder inside one that is already listed comes with it
        if depth == 0 && !real.is_dir() || too_much(&real) {
            continue;
        }
        if depth == 0 && !found.insert(real.clone()) {
            continue;
        }
        let Ok(entries) = real.read_dir() else { continue };
        for entry in entries.flatten() {
            let Some(rest) = left.checked_sub(1) else {
                tracing::warn!("too many font files, some may not be found");
                return outermost(found);
            };
            left = rest;
            let Ok(kind) = entry.file_type() else { continue };
            if kind.is_symlink() {
                let Ok(target) = entry.path().canonicalize() else {
                    continue;
                };
                if target.starts_with(&real) || found.contains(&target) {
                    continue;
                }
                if target.is_dir() {
                    todo.push((target, 0));
                } else if let Some(folder) = target
                    .parent()
                    .filter(|p| target.starts_with(store) && !too_much(p))
                {
                    // one folder instead of its thousand files; the store has no secrets
                    found.insert(folder.into());
                } else if target.is_file() {
                    // only the file: what lies beside it is none of the helper's business
                    found.insert(target);
                }
            } else if kind.is_dir() && depth < MAX_DEPTH {
                todo.push((entry.path(), depth + 1));
            }
        }
    }
    outermost(found)
}

/// Without the folders that lie inside another one.
fn outermost(folders: BTreeSet<PathBuf>) -> Vec<PathBuf> {
    let mut out: Vec<PathBuf> = Vec::new();
    // sorted, so a folder comes before what is in it
    for folder in folders {
        if !out.iter().any(|o| folder.starts_with(o)) {
            out.push(folder);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::symlink;

    #[test]
    fn links_are_followed_to_where_the_fonts_are() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        for d in [
            "store/a/fonts/ttf",
            "store/b/fonts",
            "profile/share/fonts",
            "outside",
        ] {
            std::fs::create_dir_all(root.join(d)).unwrap();
        }
        std::fs::write(root.join("store/b/fonts/b.ttf"), "").unwrap();
        symlink(
            root.join("store/a/fonts/ttf"),
            root.join("profile/share/fonts/ttf"),
        )
        .unwrap();
        symlink(
            root.join("store/b/fonts/b.ttf"),
            root.join("profile/share/fonts/b.ttf"),
        )
        .unwrap();
        symlink(
            root.join("profile/share/fonts"),
            root.join("profile/share/fonts/loop"),
        )
        .unwrap();
        symlink(root.join("gone"), root.join("profile/share/fonts/broken")).unwrap();
        symlink(root.join("profile"), root.join("link")).unwrap();
        let real = real_folders(
            vec![root.join("link/share/fonts"), root.join("nothing"), "/".into()],
            &root.join("nix/store"),
            Some(&root.join("home/me")),
        );
        let expected = ["profile/share/fonts", "store/a/fonts/ttf", "store/b/fonts/b.ttf"];
        assert_eq!(real, expected.map(|p| root.join(p)));
    }

    #[test]
    fn a_link_never_opens_the_whole_store_or_the_home_folder() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        let (store, home) = (root.join("nix/store"), root.join("home/me"));
        let fonts = home.join(".fonts");
        for d in [&store.join("a-font/ttf"), &fonts] {
            std::fs::create_dir_all(d).unwrap();
        }
        for (i, file) in ["b-single.ttf", "a-font/ttf/a.ttf"].iter().enumerate() {
            std::fs::write(store.join(file), "").unwrap();
            symlink(store.join(file), fonts.join(format!("{i}.ttf"))).unwrap();
        }
        for (i, folder) in [&store, &home, &root.join("nix"), &root].iter().enumerate() {
            symlink(folder, fonts.join(format!("all-{i}"))).unwrap();
        }
        let asked = vec![fonts.clone(), store.clone(), home.clone(), root.clone()];
        let expected = [fonts, store.join("a-font/ttf"), store.join("b-single.ttf")];
        assert_eq!(real_folders(asked, &store, Some(&home)), expected);
    }

    #[test]
    fn nested_folders_are_listed_once() {
        let set = ["/a", "/a/b", "/ab", "/c/d"]
            .map(PathBuf::from)
            .into_iter()
            .collect();
        assert_eq!(outermost(set), ["/a", "/ab", "/c/d"].map(PathBuf::from));
    }
}
