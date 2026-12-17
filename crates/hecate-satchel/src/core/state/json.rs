use std::path::{Path, PathBuf};

use serde::{Serialize, de::DeserializeOwned};

use super::write_atomic;

/// A JSON file of Satchel's own that is read at start and written when something changed.
///
/// A file that can't be parsed is moved aside to `<name>.bad` (so the next write doesn't
/// destroy it) and the state starts empty, with a warning. A file written by a newer Satchel
/// (a higher `version`) is read as empty and never overwritten.
pub struct JsonFile<T> {
    path: PathBuf,
    read_only: bool,
    pub value: T,
}

pub trait Versioned {
    const VERSION: u32;
    fn version(&self) -> u32;
}

impl<T: Serialize + DeserializeOwned + Default + Versioned> JsonFile<T> {
    pub fn load(path: &Path) -> (JsonFile<T>, Option<String>) {
        let mut f = JsonFile {
            path: path.to_path_buf(),
            read_only: false,
            value: T::default(),
        };
        let text = match std::fs::read_to_string(path) {
            Ok(t) => t,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return (f, None),
            Err(e) => {
                f.read_only = true;
                return (f, Some(format!("{}: {e}", path.display())));
            }
        };
        match serde_json::from_str::<T>(&text) {
            Ok(v) if v.version() <= T::VERSION => {
                f.value = v;
                (f, None)
            }
            Ok(v) => {
                f.read_only = true;
                let w = format!(
                    "{}: written by a newer Satchel (version {}), not used and not overwritten",
                    path.display(),
                    v.version()
                );
                (f, Some(w))
            }
            Err(e) => {
                let mut bad = path.as_os_str().to_owned();
                bad.push(".bad");
                let moved = std::fs::rename(path, &bad).is_ok();
                if !moved {
                    f.read_only = true;
                }
                (
                    f,
                    Some(format!(
                        "{}: {e}; starting empty{}",
                        path.display(),
                        if moved {
                            ", the old file is kept as .bad"
                        } else {
                            ""
                        }
                    )),
                )
            }
        }
    }

    pub fn save(&self) -> std::io::Result<()> {
        if self.read_only {
            return Ok(());
        }
        let text = serde_json::to_vec_pretty(&self.value).map_err(std::io::Error::other)?;
        write_atomic(&self.path, &text)
    }
}
