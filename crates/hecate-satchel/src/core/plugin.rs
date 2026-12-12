//! The stub yazi's Lua plugins will plug into (plan, part 8: L1, later, maybe never).
//!
//! Two places a plugin can hook in, both defined here so nothing else has to change when L1
//! lands: an **entry** command (the keymap's `plugin <name> [args]`) and a **fetcher** (adds
//! fields to a file's metadata). Until then the registry is empty, `plugin` chords are listed
//! in the help as "plugins aren't supported yet" instead of failing the keymap, and
//! `[plugin]` in `hecate-satchel.toml` (yazi's own section) is parsed and kept.

use std::collections::BTreeMap;
use std::path::Path;

use thiserror::Error;

/// What the help says next to a `plugin` chord.
pub const UNSUPPORTED: &str = "plugins aren't supported yet";

#[derive(Debug, Error, PartialEq, Eq)]
pub enum PluginError {
    #[error("{UNSUPPORTED}: `{0}`")]
    Unsupported(String),
    #[error("plugin `{0}` has no entry point")]
    NotAnEntry(String),
    #[error("plugin `{0}` is not a fetcher")]
    NotAFetcher(String),
    #[error("plugin `{name}` failed: {message}")]
    Failed { name: String, message: String },
}

/// Metadata a fetcher adds to a file: shown in the spot, one `(label, value)` per line.
pub type Fields = Vec<(String, String)>;

pub trait Plugin: Send + Sync {
    fn name(&self) -> &str;

    /// The keymap's `plugin <name> <args>`.
    fn entry(&self, _args: &[String]) -> Result<(), PluginError> {
        Err(PluginError::NotAnEntry(self.name().to_string()))
    }

    /// A fetcher: extra metadata for one file of this mime type. Called off the UI thread.
    fn fetch(&self, _path: &Path, _mime: &str) -> Result<Fields, PluginError> {
        Err(PluginError::NotAFetcher(self.name().to_string()))
    }
}

/// The plugins that are loaded. Empty today.
#[derive(Default)]
pub struct Registry {
    plugins: BTreeMap<String, Box<dyn Plugin>>,
}

impl Registry {
    pub fn new() -> Registry {
        Registry::default()
    }

    pub fn register(&mut self, plugin: Box<dyn Plugin>) {
        self.plugins.insert(plugin.name().to_string(), plugin);
    }

    pub fn contains(&self, name: &str) -> bool {
        self.plugins.contains_key(name)
    }

    /// Runs a `plugin <name>` chord.
    pub fn entry(&self, name: &str, args: &[String]) -> Result<(), PluginError> {
        match self.plugins.get(name) {
            Some(p) => p.entry(args),
            None => Err(PluginError::Unsupported(name.to_string())),
        }
    }

    /// Runs every fetcher that applies. An error from one is returned beside the fields of the
    /// others, so a broken plugin never hides a file's metadata.
    pub fn fetch(&self, path: &Path, mime: &str) -> (Fields, Vec<PluginError>) {
        let mut fields = Vec::new();
        let mut errors = Vec::new();
        for p in self.plugins.values() {
            match p.fetch(path, mime) {
                Ok(f) => fields.extend(f),
                Err(PluginError::NotAFetcher(_)) => {}
                Err(e) => errors.push(e),
            }
        }
        (fields, errors)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RuleKind {
    Fetcher,
    Preloader,
    Previewer,
    Spotter,
}

/// One entry of yazi's `[plugin]` (`fetchers`, `preloaders`, `previewers`, `spotters`, and
/// their `prepend_` and `append_` forms).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PluginRule {
    pub kind: RuleKind,
    /// `name` (a file name glob) or `mime`, whichever the rule matched on.
    pub name: Option<String>,
    pub mime: Option<String>,
    pub run: String,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PluginConfig {
    pub rules: Vec<PluginRule>,
}

impl PluginConfig {
    pub fn from_table(t: &toml::Table, warnings: &mut Vec<String>) -> PluginConfig {
        let mut rules = Vec::new();
        for (key, value) in t {
            let base = key
                .strip_prefix("prepend_")
                .or_else(|| key.strip_prefix("append_"))
                .unwrap_or(key);
            let kind = match base {
                "fetchers" => RuleKind::Fetcher,
                "preloaders" => RuleKind::Preloader,
                "previewers" => RuleKind::Previewer,
                "spotters" => RuleKind::Spotter,
                _ => {
                    warnings.push(format!("[plugin] unknown key `{key}`, ignored"));
                    continue;
                }
            };
            let Some(list) = value.as_array() else {
                warnings.push(format!("[plugin] `{key}` is not an array, ignored"));
                continue;
            };
            for item in list {
                let Some(r) = item.as_table() else {
                    warnings.push(format!("[plugin] `{key}` has an entry that is not a table"));
                    continue;
                };
                let Some(run) = r.get("run").and_then(|v| v.as_str()) else {
                    warnings.push(format!("[plugin] `{key}` has an entry without `run`"));
                    continue;
                };
                let text = |k: &str| r.get(k).and_then(|v| v.as_str()).map(str::to_string);
                rules.push(PluginRule {
                    kind,
                    name: text("name").or_else(|| text("url")),
                    mime: text("mime"),
                    run: run.to_string(),
                });
            }
        }
        PluginConfig { rules }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Hello;
    impl Plugin for Hello {
        fn name(&self) -> &str {
            "hello"
        }
        fn entry(&self, args: &[String]) -> Result<(), PluginError> {
            if args.is_empty() {
                Ok(())
            } else {
                Err(PluginError::Failed {
                    name: "hello".into(),
                    message: "no args".into(),
                })
            }
        }
        fn fetch(&self, _: &Path, mime: &str) -> Result<Fields, PluginError> {
            Ok(vec![("seen".into(), mime.into())])
        }
    }

    struct Broken;
    impl Plugin for Broken {
        fn name(&self) -> &str {
            "broken"
        }
        fn fetch(&self, _: &Path, _: &str) -> Result<Fields, PluginError> {
            Err(PluginError::Failed {
                name: "broken".into(),
                message: "boom".into(),
            })
        }
    }

    #[test]
    fn an_empty_registry_reports_unsupported() {
        let r = Registry::new();
        assert_eq!(
            r.entry("zoxide", &[]),
            Err(PluginError::Unsupported("zoxide".into()))
        );
        assert!(r.entry("x", &[]).unwrap_err().to_string().contains(UNSUPPORTED));
        assert_eq!(r.fetch(Path::new("/a"), "text/plain"), (vec![], vec![]));
    }

    #[test]
    fn registered_plugins_run() {
        let mut r = Registry::new();
        r.register(Box::new(Hello));
        r.register(Box::new(Broken));
        assert!(r.contains("hello"));
        assert!(r.entry("hello", &[]).is_ok());
        assert!(matches!(
            r.entry("hello", &["x".into()]),
            Err(PluginError::Failed { .. })
        ));
        assert_eq!(
            r.entry("broken", &[]),
            Err(PluginError::NotAnEntry("broken".into()))
        );
        let (fields, errors) = r.fetch(Path::new("/a"), "text/plain");
        assert_eq!(fields, vec![("seen".to_string(), "text/plain".to_string())]);
        assert_eq!(errors.len(), 1);
    }

    #[test]
    fn yazi_plugin_section_is_parsed() {
        let t: toml::Table = r#"
prepend_fetchers = [
  { id = "git", name = "*", run = "git" },
  { id = "mime", mime = "image/*", run = "mime-ext" },
]
previewers = [ { name = "*.md", run = "glow" } ]
sillies = []
bad = 3
append_spotters = [ { name = "*" } ]
"#
        .parse()
        .unwrap();
        let mut w = Vec::new();
        let c = PluginConfig::from_table(&t, &mut w);
        assert_eq!(c.rules.len(), 3);
        assert_eq!(c.rules[0].kind, RuleKind::Fetcher);
        assert_eq!(c.rules[0].name.as_deref(), Some("*"));
        assert_eq!(c.rules[1].mime.as_deref(), Some("image/*"));
        assert_eq!(c.rules[2].kind, RuleKind::Previewer);
        assert_eq!(w.len(), 3, "{w:?}");
    }
}
