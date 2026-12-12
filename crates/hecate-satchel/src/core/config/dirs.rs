use std::ffi::OsString;
use std::path::{Path, PathBuf};

/// The XDG directories, resolved once. Every other module takes a `&Dirs`, so tests point
/// them all at a temporary folder.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Dirs {
    pub home: PathBuf,
    /// `$XDG_CONFIG_HOME`
    pub config: PathBuf,
    /// `$XDG_DATA_HOME`
    pub data: PathBuf,
    /// `$XDG_STATE_HOME`
    pub state: PathBuf,
    /// `$XDG_CACHE_HOME`
    pub cache: PathBuf,
    /// `$XDG_RUNTIME_DIR`, when set.
    pub runtime: Option<PathBuf>,
}

impl Dirs {
    pub fn from_env() -> Dirs {
        Dirs::from_lookup(|k| std::env::var_os(k))
    }

    /// Resolves from any source of variables. An empty or relative value is ignored, as the
    /// XDG spec says.
    pub fn from_lookup(get: impl Fn(&str) -> Option<OsString>) -> Dirs {
        let abs = |k: &str| get(k).map(PathBuf::from).filter(|p| p.is_absolute());
        let home = abs("HOME").unwrap_or_else(|| PathBuf::from("/"));
        let under = |k: &str, rest: &str| abs(k).unwrap_or_else(|| home.join(rest));
        Dirs {
            config: under("XDG_CONFIG_HOME", ".config"),
            data: under("XDG_DATA_HOME", ".local/share"),
            state: under("XDG_STATE_HOME", ".local/state"),
            cache: under("XDG_CACHE_HOME", ".cache"),
            runtime: abs("XDG_RUNTIME_DIR"),
            home,
        }
    }

    /// Everything below one root: `root/home`, `root/home/.config`, ... For tests.
    pub fn under(root: &Path) -> Dirs {
        let home = root.join("home");
        Dirs {
            config: home.join(".config"),
            data: home.join(".local/share"),
            state: home.join(".local/state"),
            cache: home.join(".cache"),
            runtime: Some(root.join("run")),
            home,
        }
    }

    /// `$XDG_CONFIG_HOME/hecate-satchel`
    pub fn satchel_config(&self) -> PathBuf {
        self.config.join("hecate-satchel")
    }

    /// `$XDG_STATE_HOME/hecate-satchel`
    pub fn satchel_state(&self) -> PathBuf {
        self.state.join("hecate-satchel")
    }

    /// The `$XDG_DATA_DIRS` search path, with the spec's default.
    pub fn data_dirs(&self, get: impl Fn(&str) -> Option<OsString>) -> Vec<PathBuf> {
        let mut out = vec![self.data.clone()];
        let rest = get("XDG_DATA_DIRS")
            .map(|v| std::env::split_paths(&v).collect::<Vec<_>>())
            .filter(|v| !v.is_empty())
            .unwrap_or_else(|| vec![PathBuf::from("/usr/local/share"), PathBuf::from("/usr/share")]);
        out.extend(rest.into_iter().filter(|p| p.is_absolute()));
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    fn lookup(m: &[(&str, &str)]) -> impl Fn(&str) -> Option<OsString> {
        let m: HashMap<String, String> = m.iter().map(|(a, b)| (a.to_string(), b.to_string())).collect();
        move |k| m.get(k).map(OsString::from)
    }

    #[test]
    fn defaults_come_from_home() {
        let d = Dirs::from_lookup(lookup(&[("HOME", "/home/u")]));
        assert_eq!(d.config, Path::new("/home/u/.config"));
        assert_eq!(d.state, Path::new("/home/u/.local/state"));
        assert_eq!(
            d.satchel_state(),
            Path::new("/home/u/.local/state/hecate-satchel")
        );
        assert_eq!(d.runtime, None);
    }

    #[test]
    fn xdg_variables_win_unless_empty_or_relative() {
        let d = Dirs::from_lookup(lookup(&[
            ("HOME", "/home/u"),
            ("XDG_CONFIG_HOME", "/cfg"),
            ("XDG_DATA_HOME", ""),
            ("XDG_STATE_HOME", "relative/state"),
            ("XDG_RUNTIME_DIR", "/run/user/1000"),
        ]));
        assert_eq!(d.config, Path::new("/cfg"));
        assert_eq!(d.data, Path::new("/home/u/.local/share"));
        assert_eq!(d.state, Path::new("/home/u/.local/state"));
        assert_eq!(d.runtime.as_deref(), Some(Path::new("/run/user/1000")));
    }

    #[test]
    fn data_dirs_have_the_spec_default() {
        let d = Dirs::from_lookup(lookup(&[("HOME", "/h")]));
        let v = d.data_dirs(lookup(&[]));
        assert_eq!(v[0], Path::new("/h/.local/share"));
        assert_eq!(v[2], Path::new("/usr/share"));
        let v = d.data_dirs(lookup(&[("XDG_DATA_DIRS", "/a:/b:rel")]));
        assert_eq!(
            v,
            vec![PathBuf::from("/h/.local/share"), "/a".into(), "/b".into()]
        );
    }
}
