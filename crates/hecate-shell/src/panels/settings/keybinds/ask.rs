//! What the keybinds page and the cheat sheet ask hecate: its binds by layer, and to read a
//! pressed set of keys.

use std::path::{Path, PathBuf};

use haiiro_iced::iced;
use hecate_ipc::{Chord, Payload, Request};
use iced::futures::SinkExt;

use crate::ipc::compositor::request;
use crate::panels::keys::binds::{Edits, Layers};

/// hecate's binds. With `own` (the file the page writes and what is in it) also what they would
/// be without it.
pub async fn layers(own: Option<(&str, &Edits)>) -> Result<Layers, String> {
    let ask = async |without: Option<&str>| {
        let without = without.map(str::to_owned);
        match request(Request::BindLayers { without }).await {
            Ok(Payload::BindLayers(b)) => Ok(b),
            Ok(_) => Err("hecate answered something else".to_owned()),
            Err(e) if e.contains("unknown variant") => {
                Err("this hecate is older than the shell: log out and in once".to_owned())
            }
            Err(e) => Err(e),
        }
    };
    let now = ask(None).await?;
    let without = match own {
        Some((file, _)) => ask(Some(file)).await.ok(),
        None => None,
    };
    let names = super::super::shortcuts::list().await.unwrap_or_default();
    let nothing = Edits::new();
    Ok(Layers::new(
        &now,
        without.as_ref(),
        own.map_or(&nothing, |(_, edits)| edits),
        |owner, _| {
            let app = names.iter().find(|a| a.app_id == owner);
            Some(match app {
                Some(a) if !a.app_name.is_empty() => a.app_name.clone(),
                _ => owner.rsplit('.').next().unwrap_or(owner).to_owned(),
            })
        },
        exists,
    ))
}

/// Whether a program is there: an absolute path, or a name hecate would find. The shell's own
/// PATH starts with tools from the Nix store that hecate doesn't have, and a user service may
/// lack the profiles, so those are looked at instead.
fn exists(program: &str) -> bool {
    if program.starts_with('/') {
        return Path::new(program).exists();
    }
    let path = std::env::var_os("PATH").unwrap_or_default();
    let user = std::env::var("USER").unwrap_or_default();
    let home = PathBuf::from(std::env::var_os("HOME").unwrap_or_default());
    std::env::split_paths(&path)
        .filter(|d| !d.starts_with("/nix/store"))
        .chain([
            "/run/current-system/sw/bin".into(),
            format!("/etc/profiles/per-user/{user}/bin").into(),
            home.join(".nix-profile/bin"),
            home.join(".local/state/nix/profile/bin"),
        ])
        .any(|d| d.join(program).is_file())
}

/// Run on the services' runtime (the socket needs its reactor).
pub async fn there<T: Send + 'static>(f: impl Future<Output = T> + Send + 'static) -> Result<T, String> {
    crate::services::hub::runtime()
        .spawn(f)
        .await
        .map_err(|e| e.to_string())
}

/// Stops its task when nobody listens any more, which closes the connection and so ends
/// hecate's wait.
struct Abort(tokio::task::AbortHandle);

impl Drop for Abort {
    fn drop(&mut self) {
        self.0.abort();
    }
}

/// One wait for keys, as a subscription: `wait` with what was pressed, then nothing.
pub fn chord(wait: u64) -> impl iced::futures::Stream<Item = (u64, Result<Chord, String>)> {
    type Out = iced::futures::channel::mpsc::Sender<(u64, Result<Chord, String>)>;
    iced::stream::channel(1, async move |mut out: Out| {
        let task = crate::services::hub::runtime().spawn(request(Request::Chord));
        let _abort = Abort(task.abort_handle());
        let answer = match task.await {
            Ok(Ok(Payload::Chord { chord })) => Ok(chord),
            Ok(Ok(_)) => Err("hecate answered something else".to_owned()),
            Ok(Err(e)) => Err(e),
            Err(e) => Err(e.to_string()),
        };
        let _ = out.send((wait, answer)).await;
        iced::futures::future::pending::<()>().await;
    })
}
