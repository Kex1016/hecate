//! Search, built in: names with fd's rules, contents with ripgrep's, `f` filtering and the
//! fuzzy jump. No `fd`, `rg` or `fzf` process (plan, part 8: builtins over external apps).
//!
//! Both searches walk with the `ignore` crate (hidden files, `.gitignore`, `.ignore`, binary
//! files and other file systems are skipped unless asked for), on a few threads, and stream
//! their hits through a channel that applies backpressure. A [`Search`] is a handle: poll it
//! for hits, read its progress counters for the "searching... 12,340 files" line, cancel it, or
//! just drop it.

pub mod content;
pub mod filter;
pub mod fuzzy;
pub mod name;
mod run;

pub use content::ContentQuery;
pub use filter::{NameFilter, next_match};
pub use name::{Kind, NameQuery};
pub use run::{Event, Hit, HitKind, Options, Progress, QueryError, Search, Summary};

use std::path::Path;

/// Starts a search by name below `root`.
pub fn search_names(root: &Path, query: NameQuery, opts: Options) -> Search {
    run::start(root, opts, run::Job::Names(query))
}

/// Starts a search by file contents below `root`.
pub fn search_content(root: &Path, query: ContentQuery, opts: Options) -> Search {
    run::start(root, opts, run::Job::Content(query))
}

/// Every path below `root` that the walk keeps, up to `max`, for the fuzzy jump to rank.
/// Blocks; run it off the UI thread.
pub fn collect_paths(root: &Path, opts: Options, max: usize) -> Vec<std::path::PathBuf> {
    let q = NameQuery::parse("", Kind::Any).expect("an empty pattern is valid");
    let s = search_names(
        root,
        q,
        Options {
            max_results: max,
            ..opts
        },
    );
    let mut out = Vec::new();
    while let Some(Event::Hit(h)) = s.recv() {
        out.push(h.path);
    }
    out
}
