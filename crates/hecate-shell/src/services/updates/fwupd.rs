//! Device firmware, through `fwupdmgr --json`: the devices that take updates, the newer
//! release each one has, and what is already written and waits for a restart.

use std::collections::HashMap;
use std::future::Future;
use std::time::Duration;

use futures::stream::BoxStream;
use futures::{Stream, StreamExt};
use serde::Deserialize;
use zbus::zvariant::OwnedValue;

use super::run::{Output, run};
use super::text::{plain, visible};

const QUICK: Duration = Duration::from_secs(60);
const REFRESH: Duration = Duration::from_secs(120);

/// A list older than this is named with its date.
pub const OLD_LIST: i64 = 2 * 24 * 60 * 60;

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Release {
    pub version: String,
    /// One line or bullet each.
    pub notes: Vec<String>,
    /// Unix seconds.
    pub released: Option<i64>,
    /// "lvfs"
    pub from: String,
    /// The file and its list are signed and the signatures checked.
    pub signed: bool,
    pub size: u64,
    /// How long installing takes.
    pub seconds: Option<u64>,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Device {
    pub id: String,
    pub name: String,
    pub version: String,
    /// The maker publishes firmware for it where fwupd looks.
    pub supported: bool,
    /// Built into this computer.
    pub internal: bool,
    /// Installing needs a restart.
    pub reboot: bool,
    /// System (UEFI) firmware: handed over at install, written by the firmware at boot.
    pub capsule: bool,
    /// Mains power is missing or the battery is too low.
    pub needs_power: bool,
    /// The disk may ask for its recovery key afterwards.
    pub affects_fde: bool,
    /// It may not work while it is written.
    pub unusable: bool,
    /// Devices the same file is written to.
    pub also: Vec<String>,
    pub upgrade: Option<Release>,
    /// Installed already; takes over at the next restart.
    pub staged: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Report {
    /// Devices that take updates: those with something to do first.
    pub devices: Vec<Device>,
    /// When the newest enabled list was fetched.
    pub fetched: Option<i64>,
}

impl Report {
    /// Devices with newer firmware not yet installed.
    pub fn waiting(&self) -> impl Iterator<Item = &Device> {
        self.devices
            .iter()
            .filter(|d| d.upgrade.is_some() && d.staged.is_none())
    }

    pub fn staged(&self) -> impl Iterator<Item = &Device> {
        self.devices.iter().filter(|d| d.staged.is_some())
    }
}

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "PascalCase", default)]
struct RawRelease {
    version: String,
    remote_id: String,
    description: String,
    created: Option<i64>,
    flags: Vec<String>,
    size: Option<u64>,
    install_duration: Option<u64>,
    checksum: Vec<String>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "PascalCase", default)]
struct RawDevice {
    name: String,
    device_id: String,
    plugin: String,
    version: String,
    flags: Vec<String>,
    problems: Vec<String>,
    update_state: Option<u32>,
    composite_id: Option<String>,
    releases: Vec<RawRelease>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "PascalCase", default)]
struct Devices {
    devices: Vec<RawDevice>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "PascalCase", default)]
struct RawRemote {
    kind: String,
    enabled: serde_json::Value,
    mtime: Option<i64>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "PascalCase", default)]
struct Remotes {
    remotes: Vec<RawRemote>,
}

/// UpdateState: written but not yet in effect.
const PENDING: u32 = 1;
const NEEDS_REBOOT: u32 = 4;

fn waits_for_restart(state: Option<u32>) -> bool {
    matches!(state, Some(PENDING | NEEDS_REBOOT))
}

/// A release's description (a little HTML) as lines.
pub fn lines(html: &str) -> Vec<String> {
    let html = html
        .replace("</p>", "\n")
        .replace("</li>", "\n")
        .replace("<ul>", "\n")
        .replace("<ol>", "\n");
    let mut plain = String::new();
    let mut tag = false;
    for c in html.chars() {
        match c {
            '<' => tag = true,
            '>' if tag => tag = false,
            _ if !tag => plain.push(c),
            _ => {}
        }
    }
    plain
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&apos;", "'")
        .replace("&amp;", "&")
        .lines()
        .map(|l| {
            l.split_whitespace()
                .collect::<Vec<_>>()
                .join(" ")
                .chars()
                .filter(|&c| visible(c))
                .take(200)
                .collect::<String>()
        })
        .filter(|l| !l.is_empty())
        .take(12)
        .collect()
}

fn release(r: &RawRelease) -> Release {
    let has = |f: &str| r.flags.iter().any(|x| x == f);
    Release {
        version: plain(&r.version, 40),
        notes: lines(&r.description),
        released: r.created.filter(|&c| c > 0),
        from: plain(&r.remote_id, 40),
        signed: has("trusted-payload") && has("trusted-metadata"),
        size: r.size.unwrap_or(0),
        seconds: r.install_duration.filter(|&s| s > 0),
    }
}

/// The devices of `get-devices`, with the releases of `get-updates` and what `get-history`
/// says is waiting for a restart.
fn join(devices: Devices, updates: Devices, history: Devices) -> Vec<Device> {
    // the checksums of each device's update, to tell which are written together
    let upgrades: HashMap<&str, &RawRelease> = updates
        .devices
        .iter()
        .filter_map(|u| {
            let r = u
                .releases
                .iter()
                .find(|r| r.flags.iter().any(|f| f == "is-upgrade"))?;
            Some((u.device_id.as_str(), r))
        })
        .collect();
    let together: HashMap<String, Vec<String>> = devices
        .devices
        .iter()
        .filter_map(|d| {
            let (composite, release) = (d.composite_id.as_ref()?, upgrades.get(d.device_id.as_str())?);
            let others: Vec<String> = devices
                .devices
                .iter()
                .filter(|o| o.device_id != d.device_id && o.composite_id.as_ref() == Some(composite))
                .filter(|o| {
                    upgrades
                        .get(o.device_id.as_str())
                        .is_some_and(|r| r.checksum.iter().any(|c| release.checksum.contains(c)))
                })
                .map(|o| plain(&o.name, 60))
                .collect();
            Some((d.device_id.clone(), others))
        })
        .collect();
    let mut found: Vec<Device> = devices
        .devices
        .into_iter()
        .filter(|d| d.flags.iter().any(|f| f == "updatable"))
        .map(|d| {
            let has = |f: &str| d.flags.iter().any(|x| x == f);
            // fwupd lists the newest first; downgrades and reinstalls are not updates
            let upgrade = updates
                .devices
                .iter()
                .find(|u| u.device_id == d.device_id)
                .and_then(|u| {
                    u.releases
                        .iter()
                        .find(|r| r.flags.iter().any(|f| f == "is-upgrade"))
                })
                .map(release);
            let waiting = history
                .devices
                .iter()
                .find(|h| h.device_id == d.device_id && waits_for_restart(h.update_state));
            let staged = if waiting.is_some() || waits_for_restart(d.update_state) || has("needs-activation")
            {
                waiting
                    .and_then(|h| h.releases.first())
                    .map(|r| plain(&r.version, 40))
                    .or_else(|| upgrade.as_ref().map(|u| u.version.clone()))
                    .or_else(|| Some(String::new()))
            } else {
                None
            };
            Device {
                supported: has("supported"),
                internal: has("internal"),
                reboot: has("needs-reboot") || has("needs-shutdown"),
                capsule: d.plugin == "uefi_capsule",
                needs_power: d
                    .problems
                    .iter()
                    .any(|p| p == "require-ac-power" || p == "system-power-too-low"),
                affects_fde: has("affects-fde"),
                unusable: !has("usable-during-update"),
                also: together.get(&d.device_id).cloned().unwrap_or_default(),
                id: d.device_id,
                name: plain(&d.name, 60),
                version: plain(&d.version, 40),
                upgrade,
                staged,
            }
        })
        .collect();
    found.sort_by_key(|d| (d.staged.is_none() && d.upgrade.is_none(), !d.supported));
    found
}

/// The newest fetch among the enabled lists that are downloaded; `Some(0)` when there is such a
/// list and it was never fetched.
fn fetched(remotes: &Remotes) -> Option<i64> {
    remotes
        .remotes
        .iter()
        .filter(|r| r.kind == "download")
        .filter(|r| r.enabled.as_bool() != Some(false) && r.enabled.as_str() != Some("false"))
        .map(|r| r.mtime.unwrap_or(0).max(0))
        .max()
}

/// The words of fwupd's error, in JSON or as text.
fn error_message(out: &Output) -> Option<String> {
    let json: Option<serde_json::Value> = serde_json::from_str(&out.stdout).ok();
    json.as_ref()
        .and_then(|j| j.get("Error")?.get("Message")?.as_str())
        .map(str::to_owned)
        .or_else(|| {
            out.stderr
                .lines()
                .rev()
                .find(|l| !l.trim().is_empty())
                .map(|l| l.trim().to_owned())
        })
}

/// `fwupdmgr`, or a test's stand-in.
pub(crate) trait Tool: Sync {
    fn run(&self, args: &[&str], limit: Duration) -> impl Future<Output = Option<Output>> + Send;
}

struct Installed;

impl Tool for Installed {
    async fn run(&self, args: &[&str], limit: Duration) -> Option<Output> {
        run("fwupdmgr", args, "", limit).await
    }
}

async fn json<T: Default + for<'de> Deserialize<'de>>(
    tool: &impl Tool,
    what: &str,
) -> Option<Result<T, String>> {
    let out = tool
        .run(&[what, "--json", "--no-unreported-check"], QUICK)
        .await?;
    // "nothing to report" comes back as an error from some of these
    let nothing = |m: &str| {
        let m = m.to_lowercase();
        m.contains("no history") || m.contains("nothing to do") || m.contains("no updat")
    };
    if !out.ok {
        let why = error_message(&out).unwrap_or_else(|| "fwupd failed".into());
        return Some(if nothing(&why) { Ok(T::default()) } else { Err(why) });
    }
    Some(serde_json::from_str(&out.stdout).map_err(|_| "couldn't read fwupd's answer".to_owned()))
}

/// Whether this machine has `fwupdmgr`.
pub async fn present() -> bool {
    Installed.run(&["--version"], QUICK).await.is_some()
}

/// The devices and what waits for them. `Ok(None)`: no fwupd here, no device that takes
/// firmware, or no list of firmware yet and none to be had.
pub async fn check() -> Result<Option<Report>, String> {
    check_with(&Installed).await
}

async fn remotes(tool: &impl Tool) -> Result<Option<i64>, String> {
    let remotes: Remotes = json(tool, "get-remotes").await.ok_or("fwupd didn't answer")??;
    Ok(fetched(&remotes))
}

async fn check_with(tool: &impl Tool) -> Result<Option<Report>, String> {
    let devices: Devices = match json(tool, "get-devices").await {
        Some(d) => d?,
        None if tool.run(&["--version"], QUICK).await.is_some() => return Err("fwupd didn't answer".into()),
        None => return Ok(None),
    };
    if !devices
        .devices
        .iter()
        .any(|d| d.flags.iter().any(|f| f == "updatable"))
    {
        return Ok(None);
    }
    let mut fetched = remotes(tool).await?;
    if fetched == Some(0) {
        // a new PC: fwupd's own timer may be hours away
        let _ = tool.run(&["refresh", "--no-unreported-check"], REFRESH).await;
        fetched = remotes(tool).await?;
        if fetched == Some(0) {
            return Ok(None);
        }
    }
    let updates: Devices = json(tool, "get-updates").await.ok_or("fwupd didn't answer")??;
    // without its history a staged install is only missed until the device says so itself
    let history: Devices = json(tool, "get-history")
        .await
        .and_then(Result::ok)
        .unwrap_or_default();
    Ok(Some(Report {
        devices: join(devices, updates, history),
        fetched,
    }))
}

/// Ask for a newer list. A failure leaves the old one, whose date the report carries.
pub async fn refresh() {
    let _ = Installed
        .run(&["refresh", "--no-unreported-check"], REFRESH)
        .await;
}

// ---- what fwupd asks for during an install ---------------------------------------------

/// `fwupdmgr` without a terminal says none of this: "unplug it and plug it back in".
async fn requests_on(conn: &zbus::Connection) -> zbus::Result<BoxStream<'static, String>> {
    // by its sender too: any program on the bus can emit a signal, and these words are shown
    let rule = zbus::MatchRule::builder()
        .msg_type(zbus::message::Type::Signal)
        .sender("org.freedesktop.fwupd")?
        .interface("org.freedesktop.fwupd")?
        .member("DeviceRequest")?
        .build();
    let heard = zbus::MessageStream::for_match_rule(rule, conn, Some(256)).await?;
    Ok(heard
        .filter_map(|m| async move {
            let m = m.ok()?;
            let body: (HashMap<String, OwnedValue>,) = m.body().deserialize().ok()?;
            let said = <&str>::try_from(body.0.get("UpdateMessage")?).ok()?;
            Some(plain(said, 200)).filter(|s| !s.is_empty())
        })
        .boxed())
}

/// What fwupd asks the person to do, for as long as this is listened to.
pub fn requests() -> impl Stream<Item = String> + Send {
    futures::stream::once(async {
        let conn = zbus::Connection::system().await.ok()?;
        let heard = requests_on(&conn).await.ok()?;
        // the connection lives as long as the stream
        Some(heard.map(move |said| {
            let _ = &conn;
            said
        }))
    })
    .filter_map(|s| async move { s })
    .flatten()
}

/// The arguments that install `version` on the device, asking nothing.
pub fn install_args(id: &str, version: &str) -> Vec<String> {
    [
        "install",
        id,
        version,
        "--assume-yes",
        "--no-reboot-check",
        "--no-unreported-check",
        "--no-metadata-check",
        "--no-remote-check",
    ]
    .map(str::to_owned)
    .to_vec()
}

/// `Writing: 45.0%`, as an install prints when it has no terminal: the stage and how far.
pub fn progress(line: &str) -> Option<(String, f32)> {
    let (stage, percent) = line.trim().rsplit_once(':')?;
    let percent: f32 = percent.trim().strip_suffix('%')?.parse().ok()?;
    Some((stage.trim().to_owned(), (percent / 100.).clamp(0., 1.)))
}

#[cfg(test)]
mod tests;
