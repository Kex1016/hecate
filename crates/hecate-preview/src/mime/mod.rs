//! shared-mime-info in process: the `globs2`, `magic`, `aliases`, `subclasses`, `icons` and
//! `generic-icons` files of every `mime` directory on `$XDG_DATA_HOME:$XDG_DATA_DIRS`, the way
//! the [spec] reads them, with no `file` process and no per-name linear glob scan.
//!
//! - **Names** ([`MimeDb::by_name`]) are O(1) for almost every file: literal names and simple
//!   `*.ext` globs (multi-dot ones like `*.tar.gz` too) sit in hash maps, case-sensitive ones
//!   apart; only real globs (`[Mm]akefile`, `*.so.[0-9]*`, `README*`) are matched one by one.
//!   Weights decide; equal weights fall to the longest pattern; what is still tied comes back
//!   [`Guess::ambiguous`] with every candidate, so the caller can sniff.
//! - **Content** ([`MimeDb::by_content`]) runs the magic rules, highest priority first, on bytes
//!   the caller read (the start of the file; [`MimeDb::sniff_len`] says how many matter).
//! - [`MimeDb::guess`] combines them as the spec says: an unambiguous name wins; otherwise the
//!   candidate that magic agrees with (equal or a subclass); otherwise magic; otherwise text or
//!   binary by a look at the bytes.
//!
//! Names are raw bytes (`OsStr`), so non-UTF-8 names work. [`MimeDb`] is `Send + Sync`: load
//! it once and share an `Arc` between workers.
//!
//! [spec]: https://specifications.freedesktop.org/shared-mime-info-spec/latest/

mod glob;
mod magic;

use std::collections::{HashMap, HashSet};
use std::ffi::OsStr;
use std::fmt;
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::sync::Arc;

pub use magic::MagicRule;

/// A mime type, interned (cheap to clone and compare).
#[derive(Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Mime(Arc<str>);

impl Mime {
    pub fn new(s: &str) -> Self {
        Mime(Arc::from(s.to_ascii_lowercase()))
    }
    pub fn as_str(&self) -> &str {
        &self.0
    }
    /// `image` of `image/png`.
    pub fn media(&self) -> &str {
        self.0.split_once('/').map_or(&self.0, |(m, _)| m)
    }
    /// `png` of `image/png`.
    pub fn subtype(&self) -> &str {
        self.0.split_once('/').map_or("", |(_, s)| s)
    }
}

impl fmt::Debug for Mime {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{:?}", &*self.0)
    }
}

impl fmt::Display for Mime {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl AsRef<str> for Mime {
    fn as_ref(&self) -> &str {
        &self.0
    }
}

pub const OCTET_STREAM: &str = "application/octet-stream";
pub const TEXT_PLAIN: &str = "text/plain";
pub const DIRECTORY: &str = "inode/directory";

/// The answer from a name.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Guess {
    /// The best match (the first candidate).
    pub mime: Mime,
    /// More than one type matched at the same weight and pattern length: sniff to decide.
    pub ambiguous: bool,
    /// Every type that tied, best first (one entry when not ambiguous).
    pub candidates: Vec<Mime>,
}

#[derive(Debug, Clone)]
struct GlobEntry {
    mime: Mime,
    weight: u32,
    /// Pattern length, the tie-breaker at equal weight.
    len: usize,
}

/// The loaded database.
#[derive(Default)]
pub struct MimeDb {
    /// Literal file names, case-sensitive and lowercased.
    literal_cs: HashMap<Vec<u8>, Vec<GlobEntry>>,
    literal: HashMap<Vec<u8>, Vec<GlobEntry>>,
    /// `*.<suffix>` globs, keyed by the suffix without its dot.
    ext_cs: HashMap<Vec<u8>, Vec<GlobEntry>>,
    ext: HashMap<Vec<u8>, Vec<GlobEntry>>,
    /// Everything else.
    globs: Vec<(glob::Pattern, GlobEntry)>,
    magic: Vec<magic::Match>,
    aliases: HashMap<Mime, Mime>,
    parents: HashMap<Mime, Vec<Mime>>,
    icons: HashMap<Mime, String>,
    generic_icons: HashMap<Mime, String>,
    /// Where the per-type XML files live, most important first (for comments).
    dirs: Vec<PathBuf>,
    sniff_len: usize,
}

impl fmt::Debug for MimeDb {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("MimeDb")
            .field("dirs", &self.dirs)
            .field("literals", &(self.literal.len() + self.literal_cs.len()))
            .field("extensions", &(self.ext.len() + self.ext_cs.len()))
            .field("globs", &self.globs.len())
            .field("magic", &self.magic.len())
            .finish()
    }
}

/// The `mime` directories of the XDG base directories, most important first.
pub fn data_dirs() -> Vec<PathBuf> {
    let mut out = Vec::new();
    let home = std::env::var_os("XDG_DATA_HOME")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".local/share")));
    out.extend(home);
    let dirs = std::env::var_os("XDG_DATA_DIRS")
        .filter(|d| !d.is_empty())
        .unwrap_or_else(|| "/usr/local/share:/usr/share".into());
    out.extend(std::env::split_paths(&dirs).filter(|p| p.is_absolute()));
    let mut seen = HashSet::new();
    out.into_iter()
        .map(|d| d.join("mime"))
        .filter(|d| seen.insert(d.clone()))
        .collect()
}

impl MimeDb {
    /// Load every `mime` directory of the XDG data dirs. Missing or broken files are skipped.
    pub fn load() -> Self {
        Self::from_dirs(&data_dirs())
    }

    /// Load these `mime` directories, most important first.
    pub fn from_dirs<P: AsRef<Path>>(dirs: &[P]) -> Self {
        let mut db = MimeDb::default();
        // Least important first, so a more important directory's `__NOGLOBS__` and entries
        // replace what came before.
        for dir in dirs.iter().rev() {
            let dir = dir.as_ref();
            if !dir.is_dir() {
                continue;
            }
            db.dirs.insert(0, dir.to_path_buf());
            if let Ok(s) = std::fs::read(dir.join("globs2")) {
                db.read_globs2(&s);
            }
            if let Ok(s) = std::fs::read(dir.join("magic")) {
                match magic::parse(&s) {
                    Ok(m) => db.add_magic(m),
                    Err(e) => tracing::debug!("{}: {e}", dir.join("magic").display()),
                }
            }
            if let Ok(s) = std::fs::read_to_string(dir.join("aliases")) {
                for (a, b) in pairs(&s, ' ') {
                    db.aliases.insert(Mime::new(a), Mime::new(b));
                }
            }
            if let Ok(s) = std::fs::read_to_string(dir.join("subclasses")) {
                for (a, b) in pairs(&s, ' ') {
                    let list = db.parents.entry(Mime::new(a)).or_default();
                    let b = Mime::new(b);
                    if !list.contains(&b) {
                        list.push(b);
                    }
                }
            }
            if let Ok(s) = std::fs::read_to_string(dir.join("icons")) {
                for (a, b) in pairs(&s, ':') {
                    db.icons.insert(Mime::new(a), b.to_string());
                }
            }
            if let Ok(s) = std::fs::read_to_string(dir.join("generic-icons")) {
                for (a, b) in pairs(&s, ':') {
                    db.generic_icons.insert(Mime::new(a), b.to_string());
                }
            }
        }
        db.magic.sort_by_key(|m| std::cmp::Reverse(m.priority));
        db.sniff_len = db.magic.iter().map(|m| m.extent()).max().unwrap_or(0);
        db
    }

    fn add_magic(&mut self, m: Vec<magic::Match>) {
        // A type described again in a more important directory replaces the older rules.
        let new: HashSet<&Mime> = m.iter().map(|x| &x.mime).collect();
        self.magic.retain(|x| !new.contains(&x.mime));
        let m: Vec<_> = m.into_iter().collect();
        self.magic.extend(m);
    }

    fn read_globs2(&mut self, data: &[u8]) {
        for line in data.split(|&b| b == b'\n') {
            if line.is_empty() || line[0] == b'#' {
                continue;
            }
            let mut parts = line.splitn(4, |&b| b == b':');
            let (Some(weight), Some(mime), Some(pattern)) = (parts.next(), parts.next(), parts.next()) else {
                continue;
            };
            let flags = parts.next().unwrap_or(b"");
            let Ok(mime) = std::str::from_utf8(mime) else {
                continue;
            };
            let mime = Mime::new(mime);
            if pattern == b"__NOGLOBS__" {
                self.remove_globs(&mime);
                continue;
            }
            let weight = std::str::from_utf8(weight)
                .ok()
                .and_then(|w| w.parse().ok())
                .unwrap_or(50);
            let cs = flags.split(|&b| b == b',').any(|f| f == b"cs");
            self.add_glob(pattern, mime, weight, cs);
        }
    }

    fn remove_globs(&mut self, mime: &Mime) {
        for map in [
            &mut self.literal,
            &mut self.literal_cs,
            &mut self.ext,
            &mut self.ext_cs,
        ] {
            for v in map.values_mut() {
                v.retain(|e| &e.mime != mime);
            }
        }
        self.globs.retain(|(_, e)| &e.mime != mime);
    }

    fn add_glob(&mut self, pattern: &[u8], mime: Mime, weight: u32, cs: bool) {
        let entry = GlobEntry {
            mime,
            weight,
            len: pattern.len(),
        };
        let key = |p: &[u8]| if cs { p.to_vec() } else { p.to_ascii_lowercase() };
        let push = |map: &mut HashMap<Vec<u8>, Vec<GlobEntry>>, k: Vec<u8>, e: GlobEntry| {
            let v = map.entry(k).or_default();
            if !v
                .iter()
                .any(|x| x.mime == e.mime && x.weight == e.weight && x.len == e.len)
            {
                v.push(e);
            }
        };
        if !glob::has_wildcards(pattern) {
            let map = if cs {
                &mut self.literal_cs
            } else {
                &mut self.literal
            };
            push(map, key(pattern), entry);
        } else if let Some(suffix) = pattern.strip_prefix(b"*.")
            && !glob::has_wildcards(suffix)
        {
            let map = if cs { &mut self.ext_cs } else { &mut self.ext };
            push(map, key(suffix), entry);
        } else {
            self.globs.push((glob::Pattern::new(pattern, cs), entry));
        }
    }

    /// The type of a file name (the last component only; a path is cut to its name).
    pub fn by_name(&self, name: &OsStr) -> Option<Guess> {
        let bytes = name.as_bytes();
        let bytes = bytes.rsplit(|&b| b == b'/').next().unwrap_or(bytes);
        if bytes.is_empty() {
            return None;
        }
        let lower = bytes.to_ascii_lowercase();
        let mut found: Vec<&GlobEntry> = Vec::new();
        // Literals first: a literal name beats any pattern.
        if let Some(v) = self.literal_cs.get(bytes) {
            found.extend(v);
        }
        if let Some(v) = self.literal.get(&lower) {
            found.extend(v);
        }
        if found.is_empty() {
            // Every suffix after a dot: `a.tar.gz` tries `tar.gz` then `gz`.
            for (i, _) in bytes.iter().enumerate().filter(|(_, b)| **b == b'.') {
                let suffix = &bytes[i + 1..];
                if let Some(v) = self.ext_cs.get(suffix) {
                    found.extend(v);
                }
                if let Some(v) = self.ext.get(&lower[i + 1..]) {
                    found.extend(v);
                }
            }
            for (p, e) in &self.globs {
                if p.matches(bytes, &lower) {
                    found.push(e);
                }
            }
        }
        best(found)
    }

    /// The type magic finds in `data` (the start of a file), if any rule matches.
    pub fn by_content(&self, data: &[u8]) -> Option<Mime> {
        self.magic
            .iter()
            .find(|m| m.matches(data))
            .map(|m| m.mime.clone())
    }

    /// Every type magic finds at the highest priority that matches (for ties).
    fn by_content_all(&self, data: &[u8]) -> Vec<&magic::Match> {
        let mut out: Vec<&magic::Match> = Vec::new();
        for m in &self.magic {
            if let Some(first) = out.first()
                && m.priority < first.priority
            {
                break;
            }
            if m.matches(data) {
                out.push(m);
            }
        }
        out
    }

    /// How many leading bytes of a file magic can look at.
    pub fn sniff_len(&self) -> usize {
        self.sniff_len
    }

    /// Name and content together, as the spec combines them. `data` is the start of the file
    /// (at least [`Self::sniff_len`] bytes when the file is that long), or `None` to decide by
    /// name alone.
    pub fn guess(&self, name: &OsStr, data: Option<&[u8]>) -> Mime {
        let by_name = self.by_name(name);
        if let Some(g) = &by_name
            && !g.ambiguous
        {
            return self.unalias(&g.mime);
        }
        let Some(data) = data else {
            return by_name.map_or_else(|| Mime::new(OCTET_STREAM), |g| self.unalias(&g.mime));
        };
        let sniffed = self.by_content_all(data);
        if let Some(g) = &by_name {
            // A glob candidate that magic agrees with (the same type or a subclass of it).
            for c in &g.candidates {
                if sniffed.iter().any(|m| self.is_subclass(c, &m.mime)) {
                    return self.unalias(c);
                }
            }
        }
        if let Some(m) = sniffed.first() {
            return self.unalias(&m.mime);
        }
        if let Some(g) = by_name {
            return self.unalias(&g.mime);
        }
        if looks_like_text(data) {
            Mime::new(TEXT_PLAIN)
        } else {
            Mime::new(OCTET_STREAM)
        }
    }

    /// Read the start of `path` and [`Self::guess`] its type. Directories are
    /// `inode/directory`; files that can't be read are judged by name.
    pub fn guess_path(&self, path: &Path) -> Mime {
        if path.is_dir() {
            return Mime::new(DIRECTORY);
        }
        let name = path.file_name().unwrap_or(path.as_os_str());
        let head = read_head(path, self.sniff_len.max(512));
        self.guess(name, head.as_deref())
    }

    /// The canonical name of an alias (`application/x-pdf` → `application/pdf`).
    pub fn unalias(&self, mime: &Mime) -> Mime {
        self.aliases.get(mime).cloned().unwrap_or_else(|| mime.clone())
    }

    /// The direct parents of a type, with the spec's implicit ones (`text/*` under
    /// `text/plain`, everything but `inode/*` under `application/octet-stream`).
    pub fn parents(&self, mime: &Mime) -> Vec<Mime> {
        let mime = self.unalias(mime);
        let mut out = self.parents.get(&mime).cloned().unwrap_or_default();
        if mime.media() == "text"
            && mime.as_str() != TEXT_PLAIN
            && !out.iter().any(|m| m.as_str() == TEXT_PLAIN)
        {
            out.push(Mime::new(TEXT_PLAIN));
        }
        if mime.media() != "inode" && mime.as_str() != OCTET_STREAM && out.is_empty() {
            out.push(Mime::new(OCTET_STREAM));
        }
        out
    }

    /// Whether `mime` is `ancestor` or one of its descendants (aliases resolved).
    pub fn is_subclass(&self, mime: &Mime, ancestor: &Mime) -> bool {
        let ancestor = self.unalias(ancestor);
        let mut stack = vec![self.unalias(mime)];
        let mut seen = HashSet::new();
        while let Some(m) = stack.pop() {
            if m == ancestor {
                return true;
            }
            // `image/*`-style supertypes.
            if ancestor.subtype() == "*" && m.media() == ancestor.media() {
                return true;
            }
            if seen.insert(m.clone()) {
                stack.extend(self.parents(&m));
            }
        }
        false
    }

    /// The icon name for a type (`image-png`, or the `icons` file's entry).
    pub fn icon(&self, mime: &Mime) -> String {
        let mime = self.unalias(mime);
        self.icons
            .get(&mime)
            .cloned()
            .unwrap_or_else(|| mime.as_str().replace('/', "-"))
    }

    /// The generic icon name (`image-x-generic`).
    pub fn generic_icon(&self, mime: &Mime) -> String {
        let mime = self.unalias(mime);
        self.generic_icons
            .get(&mime)
            .cloned()
            .unwrap_or_else(|| format!("{}-x-generic", mime.media()))
    }

    /// The human description of a type ("PNG image"), in `lang` (`de`, `pt_BR`) when the
    /// database has it, else the default. Read from `<dir>/<media>/<subtype>.xml`.
    pub fn comment(&self, mime: &Mime, lang: Option<&str>) -> Option<String> {
        let mime = self.unalias(mime);
        for dir in &self.dirs {
            let file = dir.join(mime.media()).join(format!("{}.xml", mime.subtype()));
            if let Ok(xml) = std::fs::read_to_string(&file)
                && let Some(c) = comment_from_xml(&xml, lang)
            {
                return Some(c);
            }
        }
        None
    }

    /// Every type the database knows a glob, magic rule or parent for.
    pub fn known(&self) -> impl Iterator<Item = &Mime> {
        let mut seen = HashSet::new();
        self.literal
            .values()
            .chain(self.literal_cs.values())
            .chain(self.ext.values())
            .chain(self.ext_cs.values())
            .flatten()
            .map(|e| &e.mime)
            .chain(self.globs.iter().map(|(_, e)| &e.mime))
            .chain(self.magic.iter().map(|m| &m.mime))
            .filter(move |m| seen.insert(*m))
    }
}

fn best(found: Vec<&GlobEntry>) -> Option<Guess> {
    let top = found.iter().map(|e| (e.weight, e.len)).max()?;
    let mut candidates: Vec<Mime> = Vec::new();
    for e in found.iter().filter(|e| (e.weight, e.len) == top) {
        if !candidates.contains(&e.mime) {
            candidates.push(e.mime.clone());
        }
    }
    Some(Guess {
        mime: candidates[0].clone(),
        ambiguous: candidates.len() > 1,
        candidates,
    })
}

fn pairs(s: &str, sep: char) -> impl Iterator<Item = (&str, &str)> {
    s.lines()
        .filter(|l| !l.is_empty() && !l.starts_with('#'))
        .filter_map(move |l| l.split_once(sep))
        .map(|(a, b)| (a.trim(), b.trim()))
}

/// Up to `n` leading bytes of a file.
pub fn read_head(path: &Path, n: usize) -> Option<Vec<u8>> {
    use std::io::Read;
    let f = std::fs::File::open(path).ok()?;
    let mut buf = Vec::with_capacity(n);
    f.take(n as u64).read_to_end(&mut buf).ok()?;
    Some(buf)
}

/// The spec's fallback: no NUL and no other control bytes in the first 128 bytes (UTF-8 is fine).
pub fn looks_like_text(data: &[u8]) -> bool {
    let head = &data[..data.len().min(128)];
    !head
        .iter()
        .any(|&b| b < 0x20 && !matches!(b, b'\n' | b'\r' | b'\t' | 0x0c | 0x1b))
}

fn comment_from_xml(xml: &str, lang: Option<&str>) -> Option<String> {
    let mut default = None;
    let mut wanted = None;
    let mut rest = xml;
    while let Some(start) = rest.find("<comment") {
        rest = &rest[start + "<comment".len()..];
        let Some(gt) = rest.find('>') else { break };
        let attrs = &rest[..gt];
        let body_start = gt + 1;
        let Some(end) = rest[body_start..].find("</comment>") else {
            break;
        };
        let text = unescape(&rest[body_start..body_start + end]);
        rest = &rest[body_start + end..];
        let attr_lang = attrs
            .split("xml:lang=\"")
            .nth(1)
            .and_then(|s| s.split('"').next());
        match attr_lang {
            None if default.is_none() => default = Some(text),
            Some(l) if Some(l) == lang && wanted.is_none() => wanted = Some(text),
            _ => {}
        }
    }
    wanted.or(default)
}

fn unescape(s: &str) -> String {
    s.replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&apos;", "'")
        .replace("&amp;", "&")
}

#[cfg(test)]
mod tests;
