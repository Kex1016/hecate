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
