//! What each role of the default apps page is: which types it covers, which apps can take it,
//! what opens it now and where that comes from, and what picking another app writes.

use std::collections::BTreeSet;
use std::path::Path;

use hecate_mimeapps::{MimeAppsFile, WRITE_FILE, WriteError, Writer, configured};

use super::entries::{Entry, Env, apps};
use crate::panels::settings::source::Mark;

/// One picker of the page.
pub struct Role {
    pub key: &'static str,
    pub name: &'static str,
    pub desc: &'static str,
    /// The types the role is about. The first decides what the row shows.
    pub primary: &'static [&'static str],
    /// An app that declares one of these is offered.
    offers: &'static [&'static str],
    /// Other types that go with the role, when a list of defaults names them.
    also: fn(&str) -> bool,
    /// Text: an editor takes every type of the role, declared or not, and a pick is kept even
    /// when it matches Nix, because Satchel only leaves Scribe for a pick made here.
    pub text: bool,
}

const fn role(
    key: &'static str,
    name: &'static str,
    desc: &'static str,
    primary: &'static [&'static str],
    offers: &'static [&'static str],
    also: fn(&str) -> bool,
) -> Role {
    Role {
        key,
        name,
        desc,
        primary,
        offers,
        also,
        text: false,
    }
}

const DOCUMENTS: &[&str] = &[
    "application/epub+zip",
    "application/x-cbz",
    "application/x-cbr",
    "application/vnd.comicbook+zip",
    "application/postscript",
    "image/vnd.djvu",
];

const ARCHIVES: &[&str] = &[
    "application/gzip",
    "application/x-7z-compressed",
    "application/x-tar",
    "application/x-compressed-tar",
    "application/x-xz-compressed-tar",
    "application/x-bzip2-compressed-tar",
    "application/x-zstd-compressed-tar",
    "application/vnd.rar",
    "application/x-cd-image",
    "application/x-iso9660-image",
];

/// Text types that don't start with `text/`, for a system whose lists don't say.
const TEXT: &[&str] = &[
    "application/json",
    "application/toml",
    "application/xml",
    "application/x-yaml",
    "application/x-shellscript",
];

pub const BROWSER: Role = role(
    "browser",
    "web browser",
    "links and web pages",
    &["x-scheme-handler/https", "x-scheme-handler/http", "text/html"],
    &["x-scheme-handler/https", "x-scheme-handler/http"],
    |t| t == "application/xhtml+xml",
);
pub const EMAIL: Role = role(
    "email",
    "email",
    "mail links",
    &["x-scheme-handler/mailto"],
    &["x-scheme-handler/mailto"],
    |_| false,
);
pub const FILES: Role = role(
    "files",
    "file manager",
    "folders",
    &["inode/directory"],
    &["inode/directory"],
    |_| false,
);
pub const ARCHIVE: Role = role(
    "archives",
    "archives",
    "zip, tar, 7z, rar and disc images",
    &["application/zip"],
    &[
        "application/zip",
        "application/x-tar",
        "application/x-compressed-tar",
    ],
    |t| ARCHIVES.contains(&t),
);
pub const EDITOR: Role = Role {
    text: true,
    ..role(
        "text",
        "text editor",
        "text, code and config files",
        &["text/plain"],
        &["text/plain"],
        |t| (t.starts_with("text/") && t != "text/html") || TEXT.contains(&t),
    )
};
pub const DOCUMENT: Role = role(
    "documents",
    "documents",
    "pdf, epub, comics and djvu",
    &["application/pdf"],
    &["application/pdf"],
    |t| DOCUMENTS.contains(&t),
);
pub const IMAGES: Role = role(
    "images",
    "images",
    "pictures",
    &["image/png", "image/jpeg"],
    &["image/png", "image/jpeg"],
    |t| t.starts_with("image/") && !DOCUMENTS.contains(&t),
);
pub const VIDEO: Role = role(
    "video",
    "video",
    "films and clips",
    &["video/mp4", "video/x-matroska"],
    &["video/mp4", "video/x-matroska"],
    |t| t.starts_with("video/") || t == "application/x-matroska",
);
pub const MUSIC: Role = role(
    "music",
    "music",
    "audio files and playlists",
    &["audio/mpeg", "audio/flac"],
    &["audio/mpeg", "audio/flac"],
    |t| t.starts_with("audio/"),
);

pub const ROLES: [&Role; 9] = [
    &BROWSER, &EMAIL, &FILES, &ARCHIVE, &EDITOR, &DOCUMENT, &IMAGES, &VIDEO, &MUSIC,
];

pub fn by_key(key: &str) -> Option<&'static Role> {
    ROLES.into_iter().find(|r| r.key == key)
}

/// The installed applications and the `mimeapps.list` files, as last read.
#[derive(Debug, Clone)]
pub struct Table {
    pub env: Env,
    pub apps: Vec<Entry>,
    /// The cascade, highest priority first.
    files: Vec<MimeAppsFile>,
}

/// One role as its row shows it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Shown {
    /// The app that opens the role now.
    pub current: Option<String>,
    /// The apps to step through, by name.
    pub candidates: Vec<String>,
    pub mark: Option<Mark>,
    /// What the Nix config says, when a change here differs from it.
    pub nix: Option<String>,
    /// Text only: nothing was picked here yet.
    pub unpicked: bool,
}

impl Table {
    pub fn load(env: Env) -> Table {
        let apps = apps(&env);
        let mut table = Table {
            env,
            apps,
            files: Vec::new(),
        };
        table.reread();
        table
    }

    /// Reads the lists again, after a write.
    pub fn reread(&mut self) {
        let desktops = self.env.desktops.join(":");
        self.files = self
            .env
            .xdg
            .load(&|k| (k == "XDG_CURRENT_DESKTOP").then(|| desktops.clone().into()));
    }

    pub fn app(&self, id: &str) -> Option<&Entry> {
        self.apps.iter().find(|a| a.id == id)
    }

    /// The app's name, with its id when another app has the same one.
    pub fn label(&self, id: &str) -> String {
        let Some(app) = self.app(id) else {
            return id.trim_end_matches(".desktop").to_owned();
        };
        let twin = self
            .apps
            .iter()
            .any(|a| a.id != app.id && a.title() == app.title());
        if twin {
            format!("{} ({})", app.title(), app.id.trim_end_matches(".desktop"))
        } else {
            app.title().to_owned()
        }
    }

    fn writer(&self) -> Writer {
        Writer::new(&self.env.xdg.config_home).store(&self.env.store)
    }

    /// Whether the Nix config owns the file the page writes.
    pub fn managed(&self) -> bool {
        self.writer().managed()
    }

    fn is_ours(&self, path: &Path) -> bool {
        path == self.env.xdg.config_home.join(WRITE_FILE)
    }

    fn removed(&self, mime: &str, id: &str) -> bool {
        self.files.iter().any(|f| f.removed(mime).iter().any(|r| r == id))
    }

    /// The first installed default for `mime` among `files`, and the file that says it.
    fn first<'a>(
        &'a self,
        files: impl Iterator<Item = &'a MimeAppsFile>,
        mime: &str,
    ) -> Option<(&'a str, &'a Path)> {
        for f in files {
            let found = f
                .defaults(mime)
                .iter()
                .find(|id| self.app(id).is_some() && !self.removed(mime, id));
            if let Some(id) = found {
                return Some((id, &f.path));
            }
        }
        None
    }

    /// What opens `mime` now.
    pub fn opens(&self, mime: &str) -> Option<&str> {
        self.first(self.files.iter(), mime).map(|(id, _)| id)
    }

    /// What would open `mime` without the page's file.
    fn base(&self, mime: &str) -> Option<(&str, &Path)> {
        self.first(self.files.iter().filter(|f| !self.is_ours(&f.path)), mime)
    }

    /// What the page's file says for `mime`.
    fn ours(&self, mime: &str) -> Option<&str> {
        self.first(self.files.iter().filter(|f| self.is_ours(&f.path)), mime)
            .map(|(id, _)| id)
    }

    /// Every type the role covers on this system.
    pub fn types(&self, role: &Role) -> Vec<String> {
        let mut out: Vec<String> = role.primary.iter().map(|t| (*t).to_owned()).collect();
        let editor = self.base("text/plain").map(|(id, _)| id);
        let named: BTreeSet<&str> = self.files.iter().flat_map(MimeAppsFile::default_types).collect();
        for t in named {
            // cakeos gives its editor a long list of application types that are text
            let like_text = role.text
                && t.starts_with("application/")
                && editor.is_some()
                && self.base(t).map(|(id, _)| id) == editor;
            if ((role.also)(t) || like_text) && !out.iter().any(|o| o == t) {
                out.push(t.to_owned());
            }
        }
        out
    }

    /// Whether `mime` goes where the role goes. A choice of its own for one type (Satchel's
    /// "always open with") does not, and the page leaves it alone.
    fn follows(&self, role: &Role, mime: &str, current: Option<&str>) -> bool {
        mime == role.primary[0] || self.ours(mime).is_none_or(|own| Some(own) == current)
    }

    pub fn shown(&self, role: &Role) -> Shown {
        let main = role.primary[0];
        let current = self.opens(main).map(str::to_owned);
        let base = self.base(main);
        let types = self.types(role);
        let changed = types
            .iter()
            .filter(|t| self.follows(role, t, current.as_deref()))
            .any(|t| match self.ours(t) {
                Some(id) => role.text || self.base(t).map(|(b, _)| b) != Some(id),
                None => false,
            });
        let from_nix = base.is_some_and(|(_, path)| self.env.in_store(path));
        let mark = if self.managed() {
            Some(Mark::NixOnly)
        } else if !from_nix {
            None
        } else if changed {
            Some(Mark::Yours)
        } else {
            Some(Mark::Nix)
        };
        let nix = (mark == Some(Mark::Yours))
            .then(|| base.map(|(id, _)| id.to_owned()))
            .flatten();

        let offered = |a: &&Entry| !a.no_display && a.mime.iter().any(|m| role.offers.contains(&m.as_str()));
        let mut ids: BTreeSet<&str> = self.apps.iter().filter(offered).map(|a| a.id.as_str()).collect();
        let listed = configured(&self.files, main);
        ids.extend(
            listed
                .iter()
                .filter(|id| self.app(id).is_some())
                .map(String::as_str),
        );
        ids.retain(|id| !self.removed(main, id));
        ids.extend(current.as_deref());
        let mut candidates: Vec<String> = ids.into_iter().map(str::to_owned).collect();
        candidates.sort_by_cached_key(|id| (self.label(id).to_lowercase(), id.clone()));
        Shown {
            unpicked: role.text && self.ours(main).is_none(),
            current,
            candidates,
            mark,
            nix,
        }
    }

    /// The app `by` steps along from the current one, if there is one there.
    pub fn neighbour(&self, role: &Role, by: i32) -> Option<String> {
        let shown = self.shown(role);
        let at = shown
            .current
            .as_ref()
            .and_then(|c| shown.candidates.iter().position(|x| x == c));
        let next = match at {
            Some(i) => i.checked_add_signed(by as isize)?,
            // nothing opens it yet: → picks the first
            None if by > 0 => 0,
            None => return None,
        };
        shown.candidates.get(next).cloned()
    }

    /// Makes `id` the app of the role, for the types that [follow](Self::follows) it. A type
    /// the app doesn't declare, and a choice that is what Nix says anyway, are left to the
    /// files below.
    pub fn choose(&mut self, role: &Role, id: &str) -> Result<(), WriteError> {
        let Some(declared) = self.app(id).map(|a| a.mime.clone()) else {
            return Ok(());
        };
        let current = self.opens(role.primary[0]).map(str::to_owned);
        let plan: Vec<(String, bool)> = self
            .types(role)
            .into_iter()
            .filter(|t| self.follows(role, t, current.as_deref()))
            .map(|t| {
                let takes = t == role.primary[0] || role.text || declared.contains(&t);
                let keep = takes && (role.text || self.base(&t).map(|(b, _)| b) != Some(id));
                (t, keep)
            })
            .collect();
        self.writer().edit(|c| {
            for (t, keep) in &plan {
                c.clear_default(t);
                if *keep {
                    c.set_default(t, id)?;
                }
            }
            Ok(())
        })?;
        self.reread();
        Ok(())
    }

    /// Back to what the files below say.
    pub fn reset(&mut self, role: &Role) -> Result<(), WriteError> {
        let current = self.opens(role.primary[0]).map(str::to_owned);
        let mut types = self.types(role);
        types.retain(|t| self.follows(role, t, current.as_deref()));
        self.writer().edit(|c| {
            for t in &types {
                c.clear_default(t);
            }
            Ok(())
        })?;
        self.reread();
        Ok(())
    }
}

#[cfg(test)]
#[path = "roles/tests.rs"]
mod tests;
