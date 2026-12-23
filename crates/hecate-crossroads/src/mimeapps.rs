//! The default apps for a content type, and "always use this", both through
//! [`hecate_mimeapps`], which Satchel and the shell's default apps page share. A choice goes to
//! `~/.config/hecate-mimeapps.list` (plan part 8), which is read before the Nix defaults and
//! leaves them as they are.

use hecate_mimeapps::{WriteError, Writer, XdgDirs, configured};

pub use hecate_mimeapps::WRITE_FILE as FILE;

use crate::desktop::bare;

fn env(key: &str) -> Option<std::ffi::OsString> {
    std::env::var_os(key)
}

/// The default apps for `content_type`, best first, without `.desktop`.
pub fn defaults_for(content_type: &str) -> Vec<String> {
    let files = XdgDirs::from_env(&env).load(&env);
    let mut out: Vec<String> = Vec::new();
    for id in configured(&files, content_type) {
        let id = bare(&id);
        if !out.iter().any(|o| o == id) {
            out.push(id.to_owned());
        }
    }
    out
}

/// "Always use this": `app_id` becomes the first choice for `content_type`.
pub fn set_default(content_type: &str, app_id: &str) -> Result<(), WriteError> {
    let dirs = XdgDirs::from_env(&env);
    Writer::new(&dirs.config_home).set_default(content_type, &format!("{}.desktop", bare(app_id)))
}
