//! A drive that says it is failing, as udisks2 reads its SMART data (again every ten minutes,
//! and it signals what changed).

use std::collections::{HashMap, HashSet};

use futures::StreamExt;
use zbus::zvariant::{OwnedObjectPath, OwnedValue};

use super::{Notice, Sources, tidy};
use crate::services::dbus;

const ROOT: &str = "/org/freedesktop/UDisks2";
const DRIVE: &str = "org.freedesktop.UDisks2.Drive";
const ATA: &str = "org.freedesktop.UDisks2.Drive.Ata";
const NVME: &str = "org.freedesktop.UDisks2.NVMe.Controller";

type Interfaces = HashMap<zbus::names::OwnedInterfaceName, HashMap<String, OwnedValue>>;

/// The drive's name if what SMART says of it is bad.
fn failing(interfaces: &Interfaces) -> Option<String> {
    let props = |name: &str| {
        interfaces
            .iter()
            .find(|(i, _)| i.as_str() == name)
            .map(|(_, p)| p)
    };
    // nothing is known until the drive has been read
    let read = |p: &HashMap<String, OwnedValue>| {
        p.get("SmartUpdated")
            .and_then(|v| u64::try_from(v).ok())
            .is_some_and(|t| t > 0)
    };
    let ata = props(ATA).is_some_and(|p| {
        read(p)
            && p.get("SmartFailing")
                .and_then(|v| bool::try_from(v).ok())
                .unwrap_or(false)
    });
    // a warm controller is not a failing one
    let nvme = props(NVME).is_some_and(|p| {
        read(p)
            && p.get("SmartCriticalWarning")
                .and_then(|v| Vec::<String>::try_from(v.try_clone().ok()?).ok())
                .is_some_and(|w| w.iter().any(|w| w != "temperature"))
    });
    if !ata && !nvme {
        return None;
    }
    let drive = props(DRIVE);
    let word = |key: &str| {
        drive
            .and_then(|p| p.get(key))
            .and_then(|v| <&str>::try_from(v).ok())
            .unwrap_or_default()
            .trim()
    };
    let name = tidy(&format!("{} {}", word("Vendor"), word("Model")));
    Some(if name.is_empty() { "A drive".into() } else { name })
}

/// Whether a signal can change which drives are failing.
fn matters(m: &zbus::Message) -> bool {
    let header = m.header();
    match header.member().map(|m| m.as_str()) {
        Some("InterfacesAdded" | "InterfacesRemoved") => true,
        Some("PropertiesChanged") => dbus::prop_change(m).is_some_and(|c| c.iface == ATA || c.iface == NVME),
        _ => false,
    }
}

pub async fn run(sources: &Sources) -> anyhow::Result<()> {
    let Some(conn) = &sources.system else {
        return Ok(());
    };
    let mut signals = dbus::all_signals(conn, sources.udisks, ROOT).await?;
    let mut owners = dbus::owner_changes(conn, sources.udisks).await?;
    let manager = zbus::fdo::ObjectManagerProxy::builder(conn)
        .destination(sources.udisks)?
        .path(ROOT)?
        .cache_properties(zbus::proxy::CacheProperties::No)
        .build()
        .await?;
    let mut said: HashSet<OwnedObjectPath> = HashSet::new();
    loop {
        match manager.get_managed_objects().await {
            Ok(objects) => {
                said.retain(|path| objects.contains_key(path));
                for (path, interfaces) in &objects {
                    if let Some(drive) = failing(interfaces)
                        && said.insert(path.clone())
                    {
                        let notice = Notice {
                            app: "storage",
                            icon: "drive-harddisk",
                            summary: "a drive is failing".into(),
                            body: format!("{drive} reports a hardware fault. Copy what matters off it."),
                            critical: true,
                            actions: &[],
                        };
                        sources.notifier.send(&notice).await;
                    }
                }
            }
            Err(e) => tracing::debug!("health: udisks2: {e}"),
        }
        loop {
            tokio::select! {
                signal = signals.next() => match signal {
                    Some(m) if matters(&m) => break,
                    Some(_) => {}
                    None => return Ok(()),
                },
                up = owners.next() => match up {
                    Some(true) => break,
                    Some(false) => {}
                    None => return Ok(()),
                },
            }
        }
    }
}
