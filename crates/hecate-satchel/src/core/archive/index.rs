//! An archive's table of contents as a tree, built from one pass over its headers and kept so
//! walking around inside doesn't read the archive again.

use std::collections::HashMap;
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use super::ffi::{self, Header};
use super::path::{browse_path, resolve_inside};
use crate::core::vfs::{Entry, Extra, Kind};

pub(crate) type NodeId = u32;

#[derive(Debug, Clone)]
pub(crate) struct Node {
    pub entry: Entry,
    pub children: Option<HashMap<OsString, NodeId>>,
    /// The header's position in the archive (the last one with this path wins), `None` for a
    /// folder only implied by its contents.
    pub header: Option<u64>,
    /// A hard link: the path (inside the archive) of the file whose data it shares.
    pub hardlink: Option<PathBuf>,
}

/// The archive's contents.
#[derive(Debug, Clone)]
pub(crate) struct Index {
    nodes: Vec<Node>,
    /// libarchive's format family and filters (outermost first).
    pub family: i32,
    pub filters: Vec<i32>,
    /// Some entry is encrypted.
    pub encrypted: bool,
    pub headers: u64,
    /// Bytes of every file's data, as the headers say.
    pub total_size: u64,
    pub files: u64,
}

pub(crate) const ROOT: NodeId = 0;

fn time(t: Option<(i64, i64)>) -> Option<SystemTime> {
    let (s, ns) = t?;
    if s >= 0 {
        UNIX_EPOCH.checked_add(Duration::new(s as u64, ns.clamp(0, 999_999_999) as u32))
    } else {
        UNIX_EPOCH.checked_sub(Duration::from_secs(s.unsigned_abs()))
    }
}

pub(crate) fn kind_of(filetype: u32) -> Kind {
    match filetype {
        ffi::AE_IFREG => Kind::File,
        ffi::AE_IFDIR => Kind::Dir,
        ffi::AE_IFLNK => Kind::Symlink,
        ffi::AE_IFIFO => Kind::Fifo,
        ffi::AE_IFSOCK => Kind::Socket,
        ffi::AE_IFCHR => Kind::CharDevice,
        ffi::AE_IFBLK => Kind::BlockDevice,
        // zip and others leave a regular file's type unset
        0 => Kind::File,
        _ => Kind::Unknown,
    }
}

/// The row a header shows as.
pub(crate) fn entry_of(name: OsString, h: &Header) -> Entry {
    let kind = if h.hardlink.is_some() && h.filetype == 0 {
        Kind::File
    } else {
        kind_of(h.filetype)
    };
    let size = h.size.unwrap_or(0);
    let type_bits = match kind {
        Kind::Dir => 0o040000,
        Kind::Symlink => 0o120000,
        Kind::Fifo => 0o010000,
        Kind::Socket => 0o140000,
        Kind::CharDevice => 0o020000,
        Kind::BlockDevice => 0o060000,
        _ => 0o100000,
    };
    Entry {
        name,
        kind,
        link_target: h.symlink.as_ref().map(PathBuf::from),
        target_kind: None,
        size,
        allocated: size,
        mode: type_bits | (h.perm & 0o7777),
        uid: h.uid.clamp(0, u32::MAX as i64) as u32,
        gid: h.gid.clamp(0, u32::MAX as i64) as u32,
        nlink: 1,
        dev: 0,
        ino: 0,
        mtime: time(h.mtime),
        atime: time(h.atime),
        ctime: time(h.ctime),
        btime: time(h.btime),
        extra: Extra::None,
    }
}

/// A folder the archive only implies (`a/` when it lists just `a/b`).
fn implied_dir(name: OsString) -> Entry {
    Entry {
        name,
        kind: Kind::Dir,
        link_target: None,
        target_kind: None,
        size: 0,
        allocated: 0,
        mode: 0o040755,
        uid: 0,
        gid: 0,
        nlink: 1,
        dev: 0,
        ino: 0,
        mtime: None,
        atime: None,
        ctime: None,
        btime: None,
        extra: Extra::None,
    }
}

impl Index {
    /// An empty index whose root shows as `root` (the archive file, as a folder).
    pub fn new(mut root: Entry) -> Self {
        root.kind = Kind::Dir;
        root.mode = 0o040000 | (root.mode & 0o7777);
        Index {
            nodes: vec![Node {
                entry: root,
                children: Some(HashMap::new()),
                header: None,
                hardlink: None,
            }],
            family: 0,
            filters: vec![],
            encrypted: false,
            headers: 0,
            total_size: 0,
            files: 0,
        }
    }

    pub fn node(&self, id: NodeId) -> &Node {
        &self.nodes[id as usize]
    }

    pub fn lookup(&self, path: &Path) -> Option<NodeId> {
        let mut id = ROOT;
        for c in path.components() {
            id = *self.nodes[id as usize].children.as_ref()?.get(c.as_os_str())?;
        }
        Some(id)
    }

    /// The children of a folder, `None` if `id` isn't one.
    pub fn children(&self, id: NodeId) -> Option<impl Iterator<Item = NodeId> + '_> {
        self.nodes[id as usize]
            .children
            .as_ref()
            .map(|c| c.values().copied())
    }

    fn child(
        &mut self,
        parent: NodeId,
        name: &std::ffi::OsStr,
        make: impl FnOnce() -> Node,
    ) -> (NodeId, bool) {
        if let Some(&id) = self.nodes[parent as usize]
            .children
            .as_ref()
            .and_then(|c| c.get(name))
        {
            return (id, false);
        }
        let id = self.nodes.len() as NodeId;
        self.nodes.push(make());
        self.nodes[parent as usize]
            .children
            .get_or_insert_with(HashMap::new)
            .insert(name.to_os_string(), id);
        (id, true)
    }

    /// Adds the header at position `ordinal`. Returns the browse path and the nodes it created
    /// (folders it implied first, then its own when new), each with its path.
    pub fn insert(&mut self, h: &Header, ordinal: u64) -> (PathBuf, Vec<(PathBuf, NodeId)>) {
        self.headers = self.headers.max(ordinal + 1);
        let path = browse_path(&h.path);
        let mut created = Vec::new();
        let comps: Vec<&std::ffi::OsStr> = path.iter().collect();
        let Some((last, dirs)) = comps.split_last() else {
            // the archive's own root (`./`): nothing to show
            return (path, created);
        };
        let mut id = ROOT;
        let mut at = PathBuf::new();
        for d in dirs {
            at.push(d);
            let (next, new) = self.child(id, d, || Node {
                entry: implied_dir(d.to_os_string()),
                children: Some(HashMap::new()),
                header: None,
                hardlink: None,
            });
            // a file where a folder must be (a damaged or hostile archive): it becomes one
            let n = &mut self.nodes[next as usize];
            if n.children.is_none() {
                n.children = Some(HashMap::new());
                n.entry.kind = Kind::Dir;
            }
            if new {
                created.push((at.clone(), next));
            }
            id = next;
        }
        let entry = entry_of(last.to_os_string(), h);
        let is_dir = entry.kind == Kind::Dir;
        let hardlink = h.hardlink.as_ref().map(|t| browse_path(t));
        if !is_dir && hardlink.is_none() && entry.kind == Kind::File {
            self.total_size += entry.size;
            self.files += 1;
        }
        self.encrypted |= h.encrypted;
        let node = Node {
            entry,
            children: is_dir.then(HashMap::new),
            header: Some(ordinal),
            hardlink,
        };
        let (me, new) = self.child(id, last, || node.clone());
        if new {
            created.push((path.clone(), me));
        } else {
            // a later header with the same path wins, but a folder keeps what's in it
            let old = &mut self.nodes[me as usize];
            let children = if is_dir {
                old.children.take().or_else(|| Some(HashMap::new()))
            } else {
                None
            };
            *old = Node { children, ..node };
        }
        (path, created)
    }

    /// Fills in what can only be known at the end: what symlinks point at and the sizes of hard
    /// links.
    pub fn finish(&mut self) {
        let mut paths = Vec::new();
        self.walk(ROOT, &mut PathBuf::new(), &mut paths);
        for (path, id) in paths {
            let n = &self.nodes[id as usize];
            if let Some(target) = n.entry.link_target.clone() {
                let kind = resolve_inside(&path, target.as_os_str())
                    .and_then(|p| self.lookup(&p))
                    .map(|t| self.nodes[t as usize].entry.kind)
                    // one level only: a link to a link shows as unknown
                    .map(|k| if k == Kind::Symlink { Kind::Unknown } else { k });
                self.nodes[id as usize].entry.target_kind = kind;
            } else if let Some(t) = n.hardlink.clone().and_then(|t| self.lookup(&t)) {
                let size = self.nodes[t as usize].entry.size;
                self.nodes[id as usize].entry.size = size;
                self.nodes[id as usize].entry.allocated = size;
            }
        }
    }

    fn walk(&self, id: NodeId, at: &mut PathBuf, out: &mut Vec<(PathBuf, NodeId)>) {
        if let Some(c) = &self.nodes[id as usize].children {
            for (name, &child) in c {
                at.push(name);
                out.push((at.clone(), child));
                self.walk(child, at, out);
                at.pop();
            }
        }
    }

    /// Every node under `id` (not `id` itself), with paths relative to it.
    pub fn descendants(&self, id: NodeId) -> Vec<(PathBuf, NodeId)> {
        let mut out = Vec::new();
        self.walk(id, &mut PathBuf::new(), &mut out);
        out
    }

    /// The symlink's target kind, for a row listed before the index was complete.
    pub fn resolved(&self, path: &Path, entry: &mut Entry) {
        if let Some(id) = self.lookup(path) {
            entry.target_kind = self.nodes[id as usize].entry.target_kind;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::ffi::OsStr;

    fn h(path: &str, filetype: u32, size: u64) -> Header {
        Header {
            path: path.into(),
            filetype,
            perm: 0o644,
            size: Some(size),
            uid: 0,
            gid: 0,
            mtime: Some((1, 0)),
            atime: None,
            ctime: None,
            btime: None,
            symlink: None,
            hardlink: None,
            encrypted: false,
        }
    }

    #[test]
    fn implied_folders_duplicates_and_links() {
        let mut ix = Index::new(implied_dir("a.tar".into()));
        let (_, c) = ix.insert(&h("x/y/z.txt", ffi::AE_IFREG, 5), 0);
        assert_eq!(
            c.iter().map(|(p, _)| p.clone()).collect::<Vec<_>>(),
            vec![
                PathBuf::from("x"),
                PathBuf::from("x/y"),
                PathBuf::from("x/y/z.txt")
            ]
        );
        // the explicit folder header comes later and keeps the children
        let (_, c) = ix.insert(&h("x/", ffi::AE_IFDIR, 0), 1);
        assert!(c.is_empty());
        let x = ix.lookup(Path::new("x")).unwrap();
        assert_eq!(ix.node(x).header, Some(1));
        assert_eq!(ix.children(x).unwrap().count(), 1);
        // a later file with the same name wins
        ix.insert(&h("x/y/z.txt", ffi::AE_IFREG, 9), 2);
        let z = ix.lookup(Path::new("x/y/z.txt")).unwrap();
        assert_eq!((ix.node(z).entry.size, ix.node(z).header), (9, Some(2)));
        let mut l = h("x/l", ffi::AE_IFLNK, 0);
        l.symlink = Some("y".into());
        ix.insert(&l, 3);
        let mut out = h("x/out", ffi::AE_IFLNK, 0);
        out.symlink = Some("../../etc".into());
        ix.insert(&out, 4);
        let mut hl = h("hard", ffi::AE_IFREG, 0);
        hl.hardlink = Some("x/y/z.txt".into());
        ix.insert(&hl, 5);
        ix.finish();
        let get = |p: &str| ix.node(ix.lookup(Path::new(p)).unwrap()).entry.clone();
        assert_eq!(get("x/l").target_kind, Some(Kind::Dir));
        assert_eq!(get("x/out").target_kind, None);
        assert_eq!(get("hard").size, 9);
        assert_eq!(ix.headers, 6);
        assert!(ix.lookup(Path::new("nope")).is_none());
        assert_eq!(ix.node(ROOT).entry.name, OsStr::new("a.tar"));
    }
}
