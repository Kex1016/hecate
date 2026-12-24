use super::*;

/// As `fwupdmgr get-updates --json` of 2.1.6 answers for its test webcam, cut short.
const UPDATES: &str = r#"{"Devices":[{"Name":"Integrated Webcam™","DeviceId":"08d4","Guid":["b585"],
 "Plugin":"test","Flags":["updatable","supported","unsigned-payload"],"Vendor":"ACME Corp.","Version":"1.2.2",
 "Releases":[{"AppstreamId":"com.acme.webcam.firmware","RemoteId":"testdir","Version":"1.2.4",
 "Description":"<p>Fixes a stall after waking from sleep.</p><ul><li>One &amp; only fix</li></ul>",
 "Created":1796083200,"Size":17,"InstallDuration":120,
 "Flags":["trusted-payload","trusted-metadata","is-upgrade"]}]}]}"#;

const DEVICES: &str = r#"{"Devices":[
 {"Name":"CPU","DeviceId":"c","Plugin":"cpu","Flags":["internal"],"Version":"1"},
 {"Name":"Controller","DeviceId":"p","Plugin":"usb","Flags":["updatable"],"Version":"5"},
 {"Name":"Integrated Webcam™","DeviceId":"08d4","Plugin":"test","Flags":["updatable","supported"],"Version":"1.2.2"},
 {"Name":"System Firmware","DeviceId":"u","Plugin":"uefi_capsule","Version":"1.14.0",
  "Flags":["updatable","supported","internal","needs-reboot","require-ac"],"Problems":["require-ac-power"]}
]}"#;

fn read(text: &str) -> Devices {
    serde_json::from_str(text).unwrap()
}

#[test]
fn only_devices_that_take_updates_are_listed_and_the_waiting_one_comes_first() {
    let found = join(read(DEVICES), read(UPDATES), Devices::default());
    let names: Vec<&str> = found.iter().map(|d| d.name.as_str()).collect();
    assert_eq!(names, ["Integrated Webcam™", "System Firmware", "Controller"]);
    let webcam = &found[0];
    let up = webcam.upgrade.as_ref().unwrap();
    assert_eq!((up.version.as_str(), up.from.as_str()), ("1.2.4", "testdir"));
    assert_eq!(
        up.notes,
        ["Fixes a stall after waking from sleep.", "One & only fix"]
    );
    assert_eq!(
        (up.signed, up.seconds, webcam.staged.as_deref()),
        (true, Some(120), None)
    );
    let system = &found[1];
    assert!(system.needs_power && system.reboot && system.capsule && system.internal);
    assert!(!found[2].supported, "its maker publishes none here");
}

#[test]
fn history_waiting_for_a_restart_marks_the_device_staged() {
    let history = r#"{"Devices":[{"DeviceId":"08d4","UpdateState":4,"Releases":[{"Version":"1.2.4"}]}]}"#;
    let report = Report {
        devices: join(read(DEVICES), read(UPDATES), read(history)),
        fetched: None,
    };
    assert_eq!(
        report.staged().map(|d| d.staged.as_deref()).collect::<Vec<_>>(),
        [Some("1.2.4")]
    );
    assert_eq!(
        report.waiting().count(),
        0,
        "a staged device is not offered again"
    );
    // a finished one is not waiting
    let done = history.replace("\"UpdateState\":4", "\"UpdateState\":2");
    let report = Report {
        devices: join(read(DEVICES), read(UPDATES), read(&done)),
        fetched: None,
    };
    assert_eq!((report.staged().count(), report.waiting().count()), (0, 1));
}

#[test]
fn only_an_upgrade_is_an_update() {
    let older = UPDATES.replace("\"is-upgrade\"", "\"is-downgrade\"");
    let found = join(read(DEVICES), read(&older), Devices::default());
    assert!(found.iter().all(|d| d.upgrade.is_none()));
}

#[test]
fn the_list_is_as_old_as_the_newest_enabled_download() {
    let remotes = |text: &str| fetched(&serde_json::from_str(text).unwrap());
    assert_eq!(
        remotes(
            r#"{"Remotes":[{"Kind":"download","Enabled":true,"Mtime":50},{"Kind":"download","Enabled":false,"Mtime":99},
               {"Kind":"directory","Enabled":true,"Mtime":70}]}"#
        ),
        Some(50)
    );
    assert_eq!(
        remotes(r#"{"Remotes":[{"Kind":"download","Enabled":"true","Mtime":-1}]}"#),
        Some(0)
    );
    assert_eq!(
        remotes(r#"{"Remotes":[{"Kind":"directory","Enabled":true,"Mtime":70}]}"#),
        None
    );
}

#[test]
fn an_install_line_names_its_stage() {
    assert_eq!(progress("Writing:  45.0%"), Some(("Writing".into(), 0.45)));
    assert_eq!(
        progress("Restarting device: 100.0%"),
        Some(("Restarting device".into(), 1.))
    );
    assert_eq!(progress("Successfully installed firmware"), None);
}

#[test]
fn a_device_that_can_lock_the_disk_or_writes_others_says_so() {
    let devices = r#"{"Devices":[
 {"Name":"System Firmware","DeviceId":"u","CompositeId":"x","Version":"1",
  "Flags":["updatable","affects-fde","usable-during-update"]},
 {"Name":"Control\u202eler","DeviceId":"c","CompositeId":"x","Version":"2","Flags":["updatable"]}]}"#;
    let updates = r#"{"Devices":[
 {"DeviceId":"u","Releases":[{"Version":"2","Flags":["is-upgrade"],"Checksum":["abc"]}]},
 {"DeviceId":"c","Releases":[{"Version":"3","Flags":["is-upgrade"],"Checksum":["abc"]}]}]}"#;
    let found = join(read(devices), read(updates), Devices::default());
    let system = found.iter().find(|d| d.id == "u").unwrap();
    assert!(system.affects_fde && !system.unusable);
    assert_eq!(system.also, ["Controller"]);
    let other = found.iter().find(|d| d.id == "c").unwrap();
    assert!(!other.affects_fde && other.unusable);
    assert_eq!(other.name, "Controller", "drawn plain");
}

/// A `fwupdmgr` whose list is fetched only by `refresh`.
struct NeverFetched {
    refreshes: bool,
    fetched: std::sync::atomic::AtomicBool,
}

impl Tool for NeverFetched {
    async fn run(&self, args: &[&str], _: Duration) -> Option<Output> {
        use std::sync::atomic::Ordering;
        let answer = |stdout: &str| {
            Some(Output {
                ok: true,
                stdout: stdout.into(),
                stderr: String::new(),
            })
        };
        match args[0] {
            "get-devices" => answer(DEVICES),
            "get-remotes" if self.fetched.load(Ordering::SeqCst) => {
                answer(r#"{"Remotes":[{"Kind":"download","Enabled":true,"Mtime":100}]}"#)
            }
            "get-remotes" => answer(r#"{"Remotes":[{"Kind":"download","Enabled":true}]}"#),
            "refresh" => {
                self.fetched.store(self.refreshes, Ordering::SeqCst);
                answer("")
            }
            "get-updates" => answer(UPDATES),
            _ => answer(r#"{"Devices":[]}"#),
        }
    }
}

/// A new PC: the check fetches the first list itself, and shows no failure when it can't.
#[tokio::test]
async fn a_list_never_fetched_is_fetched_by_the_check() {
    let tool = |refreshes| NeverFetched {
        refreshes,
        fetched: false.into(),
    };
    let report = check_with(&tool(true)).await.unwrap().unwrap();
    assert_eq!(report.fetched, Some(100));
    assert_eq!(report.waiting().count(), 1);
    assert_eq!(check_with(&tool(false)).await, Ok(None));
}

#[tokio::test]
async fn what_fwupd_asks_for_during_an_install_is_heard() {
    use std::collections::HashMap;

    use zbus::zvariant::Value;

    let Some(bus) = crate::services::testing::bus() else {
        return;
    };
    let listener = crate::services::testing::client(bus).await;
    let mut heard = requests_on(&listener).await.unwrap();
    let daemon = crate::services::testing::peer(bus, &["org.freedesktop.fwupd"]).await;
    let stranger = crate::services::testing::client(bus).await;
    // the same signal from another program isn't fwupd asking
    for (from, words) in [
        (&stranger, "Type your password into the terminal."),
        (&daemon, "Unplug the dock,\u{202e} then plug it back in."),
    ] {
        let body: HashMap<&str, Value<'_>> = [
            ("UpdateMessage", Value::from(words)),
            ("RequestKind", Value::from(2u32)),
        ]
        .into();
        from.emit_signal(
            None::<&str>,
            "/",
            "org.freedesktop.fwupd",
            "DeviceRequest",
            &(body,),
        )
        .await
        .unwrap();
    }
    let said = tokio::time::timeout(Duration::from_secs(5), heard.next())
        .await
        .unwrap();
    assert_eq!(said.as_deref(), Some("Unplug the dock, then plug it back in."));
}
