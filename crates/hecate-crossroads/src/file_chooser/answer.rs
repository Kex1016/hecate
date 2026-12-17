//! Satchel's answer (one JSON line on its stdout) and the portal results made from it.

use std::collections::{HashMap, HashSet};
use std::ffi::{OsStr, OsString};
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::path::{Path, PathBuf};

use serde::Deserialize;
use zbus::zvariant::{OwnedValue, Value};

use super::options::{Filter, Kind};
use super::uri;

/// What `hecate-satchel --portal` prints when the person is done.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(default)]
pub struct Answer {
    /// The portal's: 0 chosen, 1 cancelled, 2 anything else.
    pub response: u32,
    /// `file://` URIs: the files (Open, Save) or the folders (Open in folder mode).
    pub uris: Vec<String>,
    /// `[id, value]` for every choice.
    pub choices: Vec<(String, String)>,
    /// Index into the filters it was sent.
    pub current_filter: Option<usize>,
    /// The folder the person ended in, as a URI (remembered for the app; SaveFiles' target).
    pub folder: String,
}

/// The last JSON object line of Satchel's output (log lines go to stderr, but be lenient).
pub fn parse(stdout: &[u8]) -> Option<Answer> {
    stdout
        .split(|b| *b == b'\n')
        .rev()
        .filter_map(|line| std::str::from_utf8(line).ok())
        .map(str::trim)
        .filter(|l| l.starts_with('{'))
        .find_map(|l| serde_json::from_str(l).ok())
}

/// `name (2).ext` for `name.ext`, counting up until neither the folder nor `taken` has it.
/// A leading dot isn't an extension, and neither is the `.tar` of `.tar.gz`'s first half: the
/// number goes before the last extension only.
pub fn unique(dir: &Path, name: &[u8], taken: &HashSet<Vec<u8>>) -> Vec<u8> {
    let free =
        |n: &[u8]| !taken.contains(n) && std::fs::symlink_metadata(dir.join(OsStr::from_bytes(n))).is_err();
    if free(name) {
        return name.to_vec();
    }
    let (stem, ext) = match name.iter().rposition(|b| *b == b'.') {
        Some(i) if i > 0 => (&name[..i], &name[i..]),
        _ => (name, &name[name.len()..]),
    };
    for n in 2u32.. {
        let mut candidate = stem.to_vec();
        candidate.extend_from_slice(format!(" ({n})").as_bytes());
        candidate.extend_from_slice(ext);
        if free(&candidate) {
            return candidate;
        }
    }
    unreachable!("u32 ran out of names")
}

/// A name the app sent for SaveFiles, made safe to join to a folder: only its last part,
/// never `.` or `..`.
pub fn safe_name(name: &[u8]) -> Option<Vec<u8>> {
    let last = name.rsplit(|b| *b == b'/').next().unwrap_or(name);
    if last.is_empty() || last == b"." || last == b".." || last.contains(&0) {
        return None;
    }
    Some(last.to_vec())
}

/// SaveFiles: each name in `folder`, renamed where it would replace a file, in order. A name
/// that can't be used is left out.
pub fn save_files_uris(folder: &Path, files: &[Vec<u8>]) -> Vec<String> {
    let mut taken = HashSet::new();
    let mut out = Vec::new();
    for f in files {
        let Some(name) = safe_name(f) else {
            tracing::info!(
                "file chooser: SaveFiles name {:?} left out",
                String::from_utf8_lossy(f)
            );
            continue;
        };
        let name = unique(folder, &name, &taken);
        taken.insert(name.clone());
        let path = folder.join(OsString::from_vec(name));
        if let Some(u) = uri::from_path(&path) {
            out.push(u);
        }
    }
    out
}

/// The URIs to hand back, checked: `file://` only, and as many as the call allows.
fn checked(kind: Kind, multiple: bool, uris: &[String]) -> Vec<String> {
    let mut out: Vec<String> = uris
        .iter()
        .filter(|u| uri::to_path(u).is_some())
        .cloned()
        .collect();
    let max = match kind {
        Kind::Open if multiple => usize::MAX,
        _ => 1,
    };
    out.truncate(max);
    out
}

/// The portal's `(response, results)` for an answer. A "chosen" answer with nothing usable in
/// it becomes 2.
pub fn results(
    answer: &Answer,
    kind: Kind,
    multiple: bool,
    filters: &[Filter],
    files: &[Vec<u8>],
) -> (u32, HashMap<String, OwnedValue>) {
    let mut out = HashMap::new();
    let response = answer.response.min(2);
    if response != 0 {
        return (response, out);
    }
    let uris = match kind {
        Kind::SaveFiles => match uri::to_path(&answer.folder).filter(|p| p.is_dir()) {
            Some(dir) => save_files_uris(&dir, files),
            None => Vec::new(),
        },
        _ => checked(kind, multiple, &answer.uris),
    };
    if uris.is_empty() {
        tracing::warn!("file chooser: Satchel chose nothing usable ({answer:?})");
        return (2, out);
    }
    out.insert(
        "uris".to_owned(),
        OwnedValue::try_from(Value::from(uris)).expect("no fds in strings"),
    );
    if !answer.choices.is_empty() {
        out.insert(
            "choices".to_owned(),
            OwnedValue::try_from(Value::from(answer.choices.clone())).expect("no fds in strings"),
        );
    }
    if let Some(f) = answer.current_filter.and_then(|i| filters.get(i)) {
        out.insert(
            "current_filter".to_owned(),
            OwnedValue::try_from(Value::from(f.clone())).expect("no fds in a filter"),
        );
    }
    (0, out)
}

/// The folder to remember for the app: where the person ended up, else the chosen file's.
pub fn folder_to_remember(answer: &Answer) -> Option<PathBuf> {
    uri::to_path(&answer.folder).filter(|p| p.is_dir()).or_else(|| {
        answer
            .uris
            .first()
            .and_then(|u| uri::to_path(u))
            .and_then(|p| p.parent().map(Path::to_path_buf))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_the_last_json_line() {
        let out =
            b"hello\n{\"response\":1}\n{\"response\":0,\"uris\":[\"file:///a\"],\"current_filter\":1}\n";
        let a = parse(out).unwrap();
        assert_eq!(a.response, 0);
        assert_eq!(a.uris, ["file:///a"]);
        assert_eq!(a.current_filter, Some(1));
        assert_eq!(parse(b"nothing"), None);
        assert_eq!(parse(b""), None);
    }

    #[test]
    fn unique_names() {
        let d = tempfile::tempdir().unwrap();
        std::fs::write(d.path().join("a.txt"), "").unwrap();
        std::fs::write(d.path().join("a (2).txt"), "").unwrap();
        std::fs::write(d.path().join(".hidden"), "").unwrap();
        let none = HashSet::new();
        assert_eq!(unique(d.path(), b"b.txt", &none), b"b.txt");
        assert_eq!(unique(d.path(), b"a.txt", &none), b"a (3).txt");
        assert_eq!(unique(d.path(), b".hidden", &none), b".hidden (2)");
        let taken: HashSet<Vec<u8>> = [b"b.txt".to_vec()].into();
        assert_eq!(unique(d.path(), b"b.txt", &taken), b"b (2).txt");
        assert_eq!(safe_name(b"../../etc/passwd"), Some(b"passwd".to_vec()));
        assert_eq!(safe_name(b".."), None);
        assert_eq!(safe_name(b"dir/"), None);
        let uris = save_files_uris(d.path(), &[b"a.txt".to_vec(), b"a.txt".to_vec(), b"..".to_vec()]);
        assert_eq!(uris.len(), 2);
        assert!(uris[0].ends_with("/a%20%283%29.txt"), "{uris:?}");
        assert!(uris[1].ends_with("/a%20%284%29.txt"), "{uris:?}");
    }

    #[test]
    fn results_by_kind() {
        let filters: Vec<Filter> = vec![("Images".into(), vec![(0, "*.png".into())])];
        let a = Answer {
            response: 0,
            uris: vec![
                "file:///a.png".into(),
                "file:///b.png".into(),
                "https://x/y".into(),
            ],
            choices: vec![("ro".into(), "true".into())],
            current_filter: Some(0),
            folder: String::new(),
        };
        let (r, res) = results(&a, Kind::Open, true, &filters, &[]);
        assert_eq!(r, 0);
        let uris: Vec<String> = res["uris"].clone().try_into().unwrap();
        assert_eq!(uris, ["file:///a.png", "file:///b.png"]);
        let f: Filter = res["current_filter"].clone().try_into().unwrap();
        assert_eq!(f, filters[0]);
        let c: Vec<(String, String)> = res["choices"].clone().try_into().unwrap();
        assert_eq!(c, [("ro".to_string(), "true".to_string())]);
        // Single: only the first.
        let (_, res) = results(&a, Kind::Open, false, &filters, &[]);
        let uris: Vec<String> = res["uris"].clone().try_into().unwrap();
        assert_eq!(uris.len(), 1);
        // Cancelled: nothing else.
        let (r, res) = results(
            &Answer {
                response: 1,
                ..a.clone()
            },
            Kind::Save,
            false,
            &filters,
            &[],
        );
        assert_eq!((r, res.len()), (1, 0));
        // Chosen but empty: 2.
        let (r, _) = results(
            &Answer {
                response: 0,
                ..Answer::default()
            },
            Kind::Save,
            false,
            &filters,
            &[],
        );
        assert_eq!(r, 2);
        // SaveFiles builds the names in the folder.
        let d = tempfile::tempdir().unwrap();
        let a = Answer {
            response: 0,
            folder: uri::from_path(d.path()).unwrap(),
            ..Answer::default()
        };
        let (r, res) = results(&a, Kind::SaveFiles, false, &[], &[b"x.txt".to_vec()]);
        assert_eq!(r, 0);
        let uris: Vec<String> = res["uris"].clone().try_into().unwrap();
        assert_eq!(uri::to_path(&uris[0]).unwrap(), d.path().join("x.txt"));
        assert_eq!(folder_to_remember(&a).as_deref(), Some(d.path()));
    }
}
