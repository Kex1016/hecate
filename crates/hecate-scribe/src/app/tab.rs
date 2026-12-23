//! One tab: an editor over a file (or a draft), what is on disk, and the facts the bars show
//! (a Nix store file, a file only root can write, the last check).

use std::path::{Path, PathBuf};

use crate::widget::document::human;
use crate::widget::highlight;
use crate::widget::{Document, Editor, Keys, OpenError};

use super::check::Report;
use super::origin::{self, Store};
use super::save::{self, OnDisk};

/// Who may write the file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Access {
    Writable,
    /// The user can't write it (or its folder, for a new file): the "save as root" bar.
    RootOnly {
        owner: String,
        mode: Option<u32>,
    },
}

pub struct Tab {
    pub id: u64,
    pub editor: Editor,
    /// The file as named (absolute, links not resolved); `None` for a draft.
    pub path: Option<PathBuf>,
    /// What was on disk when it was read or last saved; `None` for a draft or a new file.
    pub disk: Option<OnDisk>,
    pub store: Option<Store>,
    pub access: Access,
    pub check: Option<Report>,
    /// A draft's name: "draft", "draft of config.toml".
    pub draft: Option<String>,
    /// The user's own `:set ro`.
    pub held: bool,
}

/// Why a file didn't open as text.
#[derive(Debug)]
pub enum Refusal {
    /// Shown instead as a read-only tab with the hex dump.
    Binary {
        size: u64,
        hex: String,
    },
    Other(String),
}

fn owner_name(uid: u32) -> String {
    if uid == 0 {
        return "root".into();
    }
    // SAFETY: getpwuid returns a pointer into static storage or null; read at once.
    unsafe {
        let pw = libc::getpwuid(uid);
        if pw.is_null() || (*pw).pw_name.is_null() {
            return uid.to_string();
        }
        std::ffi::CStr::from_ptr((*pw).pw_name)
            .to_string_lossy()
            .into_owned()
    }
}

/// `~/x` for paths under home.
pub fn tilde(path: &Path, home: &Path) -> String {
    match path.strip_prefix(home) {
        Ok(rest) if !home.as_os_str().is_empty() && home != Path::new("/") => {
            if rest.as_os_str().is_empty() {
                "~".into()
            } else {
                format!("~/{}", rest.display())
            }
        }
        _ => path.display().to_string(),
    }
}

impl Tab {
    /// Opens `path` (absolute). A missing file is a new, empty document that saving creates.
    pub fn open(id: u64, path: &Path, keys: &Keys, home: &Path, config: &Path) -> Result<Tab, Refusal> {
        let exists = std::fs::symlink_metadata(path).is_ok();
        let (editor, disk) = if exists {
            match Editor::open(path, keys) {
                Ok(e) => {
                    // what the text is, in the bytes a save would write: a file the editor
                    // reads differently than it writes just isn't recognised (the old check)
                    let disk = e.document().file_meta().map(OnDisk::of);
                    let disk = match disk {
                        Some(d) if d.size <= save::HASH_MAX => match e.document().to_bytes() {
                            Ok(b) => Some(d.with_text(&b)),
                            Err(_) => Some(d),
                        },
                        d => d,
                    };
                    (e, disk)
                }
                Err(OpenError::Binary { size, hex }) => return Err(Refusal::Binary { size, hex }),
                Err(e) => return Err(Refusal::Other(format!("{}: {e}", path.display()))),
            }
        } else {
            let mut e = Editor::new(Document::from_text(""), keys);
            let syn = highlight::detect(Some(path), "");
            e.set_syntax(&syn.name);
            (e, None)
        };
        let mut tab = Tab {
            id,
            editor,
            path: Some(path.to_path_buf()),
            disk,
            store: None,
            access: Access::Writable,
            check: None,
            draft: None,
            held: false,
        };
        tab.refresh_facts(home, config);
        Ok(tab)
    }

    /// A draft: text with no file yet (`t`, "copy to a draft").
    pub fn draft(id: u64, text: &str, name: String, syntax: Option<&str>, keys: &Keys) -> Tab {
        let mut editor = Editor::new(Document::from_text(text), keys);
        if let Some(s) = syntax {
            editor.set_syntax(s);
        }
        Tab {
            id,
            editor,
            path: None,
            disk: None,
            store: None,
            access: Access::Writable,
            check: None,
            draft: Some(name),
            held: false,
        }
    }

    /// A binary file, shown read-only as the start of its hex dump.
    pub fn binary(id: u64, path: &Path, size: u64, hex: &str, keys: &Keys) -> Tab {
        let text = format!(
            "{} is a binary file ({}); Scribe edits text. Its first bytes:\n\n{hex}",
            path.display(),
            human(size)
        );
        let mut t = Tab::draft(id, &text, "binary".into(), None, keys);
        t.path = Some(path.to_path_buf());
        t.editor.set_read_only(Some("a binary file, shown as hex".into()));
        t
    }

    /// Looks again at where the file lives and who may write it (after opening and saving).
    pub fn refresh_facts(&mut self, home: &Path, config: &Path) {
        let Some(path) = self.path.clone() else {
            return;
        };
        self.store = origin::store(&path, home, config);
        if self.store.is_some() {
            self.editor
                .set_read_only(Some("a link into the Nix store: read-only".into()));
            self.access = Access::Writable;
            return;
        }
        self.access = if save::writable(&path) {
            Access::Writable
        } else {
            let meta = std::fs::metadata(&path)
                .ok()
                .or_else(|| path.parent().and_then(|p| std::fs::metadata(p).ok()));
            use std::os::unix::fs::MetadataExt;
            Access::RootOnly {
                owner: meta
                    .as_ref()
                    .map_or_else(|| "root".into(), |m| owner_name(m.uid())),
                mode: self.disk.map(|d| d.mode),
            }
        };
    }

    /// The tab's label: the file name, or the draft's name.
    pub fn label(&self) -> String {
        if let Some(d) = &self.draft
            && self.path.is_none()
        {
            return d.clone();
        }
        self.path
            .as_ref()
            .and_then(|p| p.file_name())
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| "draft".into())
    }

    /// The header and title's path: `~/.config/hecate/config.toml`, or the draft's name.
    pub fn shown(&self, home: &Path) -> String {
        match &self.path {
            Some(p) => tilde(p, home),
            None => self.draft.clone().unwrap_or_else(|| "draft".into()),
        }
    }

    pub fn modified(&self) -> bool {
        self.editor.document().is_modified()
    }

    /// Whether closing it loses words: changed text, or a draft with any text in it.
    pub fn unsaved(&self) -> bool {
        if self.path.is_none() {
            return self.editor.document().rope().len_chars() > 0;
        }
        self.modified() && !self.editor.document().is_read_only()
    }

    /// Whether the editor's text is read-only for a reason other than the user's `:set ro`.
    pub fn locked(&self) -> bool {
        self.editor.document().is_read_only() && !self.held
    }
}
