//! A network that wants a sign-in first, as NetworkManager's connectivity check finds it. The
//! page is the network's to write, so it opens only on a click, in the user's browser. The
//! address opened is the check's own: the network redirects it to its sign-in page.

use futures::StreamExt;
use zbus::message::Type;
use zbus::{MatchRule, MessageStream};

use super::{Notice, Sources};
use crate::services::dbus;
use crate::services::value::PropsExt;

const PATH: &str = "/org/freedesktop/NetworkManager";
const MANAGER: &str = "org.freedesktop.NetworkManager";
const SERVER: &str = "/org/freedesktop/Notifications";
// NMConnectivityState
const OFFLINE: u32 = 1;
const SIGN_IN: u32 = 2;
const ONLINE: u32 = 4;

/// What to open: NetworkManager's check address if it is plain HTTP (a sign-in page can only
/// take over that), else GNOME's.
pub fn page(uri: Option<&str>) -> String {
    match uri {
        Some(uri) if uri.starts_with("http://") => uri.to_owned(),
        _ => "http://nmcheck.gnome.org/".to_owned(),
    }
}

pub async fn run(sources: &Sources) -> anyhow::Result<()> {
    let Some(conn) = &sources.system else {
        return Ok(());
    };
    let rule = MatchRule::builder()
        .msg_type(Type::Signal)
        .sender(sources.network)?
        .interface("org.freedesktop.DBus.Properties")?
        .member("PropertiesChanged")?
        .path(PATH)?
        .arg(0, MANAGER)?
        .build();
    let mut changes = MessageStream::for_match_rule(rule, conn, Some(64)).await?;
    let mut owners = dbus::owner_changes(conn, sources.network).await?;
    let notifier = &sources.notifier;
    let rule = MatchRule::builder()
        .msg_type(Type::Signal)
        .sender(notifier.dest)?
        .interface(super::NOTIFICATIONS)?
        .path(SERVER)?
        .build();
    let mut answers = MessageStream::for_match_rule(rule, &notifier.conn, Some(64)).await?;

    let read = async |property: &str| {
        dbus::get(conn, sources.network, PATH, MANAGER, property)
            .await
            .ok()
    };
    let mut connectivity = read("Connectivity").await.and_then(|v| u32::try_from(v).ok());
    // the notice for the network we are on, and its click's activation token
    let mut shown: Option<u32> = None;
    let mut said = false;
    let mut token: Option<(u32, String)> = None;
    loop {
        match connectivity {
            Some(SIGN_IN) if !said => {
                said = true;
                shown = notifier
                    .send(&Notice {
                        app: "network",
                        icon: "network-wireless",
                        summary: "sign in to the network".into(),
                        body: "This network wants you to sign in before the internet works.".into(),
                        critical: false,
                        actions: &["default", "sign in", "sign-in", "sign in"],
                    })
                    .await;
            }
            // signed in, or gone from that network: the next one is said again
            Some(ONLINE | OFFLINE) => {
                said = false;
                if let Some(id) = shown.take() {
                    notifier.close(id).await;
                }
            }
            _ => {}
        }
        tokio::select! {
            change = changes.next() => {
                let Some(change) = change else { return Ok(()) };
                let change = change.ok().and_then(|m| dbus::prop_change(&m));
                if let Some(now) = change.and_then(|c| c.changed.i64("Connectivity")) {
                    connectivity = u32::try_from(now).ok();
                }
            }
            up = owners.next() => match up {
                Some(true) => connectivity = read("Connectivity").await.and_then(|v| u32::try_from(v).ok()),
                Some(false) => connectivity = Some(OFFLINE),
                None => return Ok(()),
            },
            answer = answers.next() => {
                let Some(Ok(answer)) = answer else { return Ok(()) };
                let header = answer.header();
                let Ok((id, word)) = answer.body().deserialize::<(u32, String)>() else {
                    continue;
                };
                if Some(id) != shown {
                    continue;
                }
                match header.member().map(|m| m.as_str()) {
                    Some("ActivationToken") => token = Some((id, word)),
                    Some("ActionInvoked") => {
                        let url = page(
                            read("ConnectivityCheckUri")
                                .await
                                .as_ref()
                                .and_then(|v| <&str>::try_from(v).ok()),
                        );
                        let mut argv = vec!["xdg-open".to_owned(), url];
                        if let Some((_, token)) = token.take().filter(|(of, _)| *of == id) {
                            argv.splice(0..0, ["env".to_owned(), format!("XDG_ACTIVATION_TOKEN={token}")]);
                        }
                        (sources.open)(argv);
                    }
                    _ => {}
                }
            }
        }
    }
}
