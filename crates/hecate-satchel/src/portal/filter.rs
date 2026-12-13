//! The app's filters: globs on the name (case does not matter, so `*.png` shows `IMG.PNG`)
//! and MIME types (with `image/*` and the shared-mime-info subclasses: `text/plain` takes
//! `text/x-python`). A folder always shows; the chooser only filters files.

use std::ffi::OsStr;
use std::sync::Arc;

use globset::{GlobBuilder, GlobSet, GlobSetBuilder};
use hecate_preview::mime::{Mime, MimeDb};

use super::FilterSpec;

struct Compiled {
    globs: GlobSet,
    mimes: Vec<String>,
    /// Matches everything (`*`, or a rule nothing could compile).
    all: bool,
    /// The one extension this filter stands for (`*.pdf` → `pdf`), for the save name.
    ext: Option<String>,
}

/// Compiled filters, in the order the app gave them.
pub struct Filters {
    list: Vec<Compiled>,
    db: Option<Arc<MimeDb>>,
}

fn single_extension(spec: &FilterSpec) -> Option<String> {
    let mut exts = spec.rules.iter().filter(|r| r.kind != "mime").filter_map(|r| {
        let ext = r.pattern.strip_prefix("*.")?;
        (!ext.is_empty()
            && ext
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-'))
        .then(|| ext.to_ascii_lowercase())
    });
    exts.next()
}

impl Filters {
    pub fn compile(specs: &[FilterSpec]) -> Filters {
        let mut need_db = false;
        let list = specs
            .iter()
            .map(|spec| {
                let mut b = GlobSetBuilder::new();
                let mut all = false;
                let mut mimes = Vec::new();
                for r in &spec.rules {
                    if r.kind == "mime" {
                        if r.pattern == "*" || r.pattern == "*/*" {
                            all = true;
                        } else {
                            need_db = true;
                            mimes.push(r.pattern.to_ascii_lowercase());
                        }
                        continue;
                    }
                    if r.pattern == "*" {
                        all = true;
                        continue;
                    }
                    match GlobBuilder::new(&r.pattern)
                        .case_insensitive(true)
                        .literal_separator(true)
                        .build()
                    {
                        Ok(g) => {
                            b.add(g);
                        }
                        Err(e) => tracing::info!("filter {:?}: {e}", r.pattern),
                    }
                }
                Compiled {
                    globs: b.build().unwrap_or_else(|_| GlobSet::empty()),
                    mimes,
                    all,
                    ext: single_extension(spec),
                }
            })
            .collect();
        Filters {
            list,
            db: need_db.then(|| Arc::new(MimeDb::load())),
        }
    }

    /// Whether filter `i` shows a file with this name and type.
    pub fn matches(&self, i: usize, name: &OsStr, mime: &str) -> bool {
        let Some(f) = self.list.get(i) else {
            return true;
        };
        if f.all || f.globs.is_match(name) {
            return true;
        }
        let mime = mime.to_ascii_lowercase();
        f.mimes.iter().any(|want| {
            if let Some(media) = want.strip_suffix("/*") {
                return mime.split('/').next() == Some(media);
            }
            if *want == mime {
                return true;
            }
            self.db
                .as_ref()
                .is_some_and(|db| db.is_subclass(&Mime::new(&mime), &Mime::new(want)))
        })
    }

    /// The extension filter `i` stands for, when it has one.
    pub fn extension(&self, i: usize) -> Option<String> {
        self.list.get(i)?.ext.clone()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::portal::Rule;

    fn spec(name: &str, rules: &[(&str, &str)]) -> FilterSpec {
        FilterSpec {
            name: name.into(),
            rules: rules
                .iter()
                .map(|(k, p)| Rule {
                    kind: k.to_string(),
                    pattern: p.to_string(),
                })
                .collect(),
        }
    }

    #[test]
    fn globs_and_types() {
        let f = Filters::compile(&[
            spec("Images", &[("glob", "*.png"), ("glob", "*.jpg")]),
            spec("All", &[("glob", "*")]),
            spec("Pictures", &[("mime", "image/*")]),
            spec("PDF", &[("mime", "application/pdf")]),
            spec("Odd", &[("glob", "[")]),
        ]);
        let n = |s: &str| OsStr::new(s).to_owned();
        assert!(f.matches(0, &n("a.png"), ""));
        assert!(f.matches(0, &n("IMG_1.JPG"), ""));
        assert!(!f.matches(0, &n("a.gif"), "image/gif"));
        assert!(f.matches(1, &n("anything"), ""));
        assert!(f.matches(2, &n("a.gif"), "image/gif"));
        assert!(!f.matches(2, &n("a.txt"), "text/plain"));
        assert!(f.matches(3, &n("x"), "application/pdf"));
        assert!(!f.matches(3, &n("x"), "text/plain"));
        assert!(!f.matches(4, &n("["), ""), "a bad glob matches nothing");
        assert!(f.matches(9, &n("x"), ""), "no such filter: everything");
        assert_eq!(f.extension(0).as_deref(), Some("png"));
        assert_eq!(f.extension(1), None);
        assert_eq!(f.extension(3), None);
        // Non-UTF-8 names still match by their bytes.
        use std::os::unix::ffi::OsStrExt;
        assert!(f.matches(0, OsStr::from_bytes(b"\xff.png"), ""));
    }
}
