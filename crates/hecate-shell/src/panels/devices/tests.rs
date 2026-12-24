use std::sync::Arc;

use super::model::{self, Action, Actions, Said, Tone};
use super::*;
use crate::config::Config;
use crate::services::udisks::{Device, Medium, Notice, NoticeKind};

fn ctx() -> Ctx {
    Ctx::new(Arc::new(Config::default()))
}

fn stick(path: &str, label: &str, mounted: bool) -> Device {
    Device {
        path: path.into(),
        node: "/dev/sdc1".into(),
        label: label.into(),
        uuid: "ABCD-1234".into(),
        fs_type: "exfat".into(),
        size: 29 * 1024 * 1024 * 1024,
        medium: Medium::Usb,
        mount_points: if mounted {
            vec![format!("/run/media/u/{label}")]
        } else {
            vec![]
        },
        can_eject: true,
        ..Device::default()
    }
}

fn locked(path: &str, label: &str) -> Device {
    Device {
        path: path.into(),
        label: label.into(),
        medium: Medium::Usb,
        locked: true,
        size: 1 << 40,
        can_eject: true,
        ..Device::default()
    }
}

fn notice(id: u64, kind: NoticeKind) -> Notice {
    Notice { id, kind }
}

fn state(devices: Vec<Device>, notices: Vec<Notice>) -> Arc<State> {
    Arc::new(State {
        devices,
        notices,
        ..State::default()
    })
}

#[test]
fn a_mount_says_what_it_mounted_and_offers_open_and_eject() {
    let devices = vec![stick("/d/1", "SANDISK", true)];
    let n = notice(
        1,
        NoticeKind::Mounted {
            device: "/d/1".into(),
            label: "SANDISK".into(),
            mount_point: "/run/media/u/SANDISK".into(),
        },
    );
    let Said::Toast(t) = model::say(&n, &devices, Some((24 << 30, 29 << 30))) else {
        panic!("a mount is a toast")
    };
    assert_eq!(t.title, "SANDISK mounted");
    assert_eq!(t.body, "29 GiB exfat · 24 GiB free · /run/media/u/SANDISK");
    assert_eq!((t.tone, t.actions), (Tone::Done, Actions::OpenEject));
    assert_eq!(t.mount_point.as_deref(), Some("/run/media/u/SANDISK"));
}

#[test]
fn a_busy_eject_counts_the_programs_and_offers_to_show_them() {
    let n = notice(
        2,
        NoticeKind::EjectFailed {
            device: "/d/1".into(),
            label: "backup".into(),
            reason: "target is busy".into(),
            holders: vec![
                Holder {
                    pid: 4412,
                    name: "kitty".into(),
                },
                Holder {
                    pid: 5120,
                    name: "scry".into(),
                },
            ],
        },
    );
    let Said::Toast(t) = model::say(&n, &[], None) else {
        panic!()
    };
    assert_eq!(t.title, "backup is busy");
    assert_eq!(t.body, "2 programs still have files open there");
    assert_eq!((t.tone, t.actions), (Tone::Failed, Actions::ShowThem));
    assert_eq!(
        model::holder_line(&Holder {
            pid: 4412,
            name: "kitty".into()
        }),
        "kitty (pid 4412)"
    );
}

#[test]
fn every_notice_kind_has_words_or_is_deliberately_quiet() {
    let kinds = [
        NoticeKind::Unmounted {
            device: "d".into(),
            label: "l".into(),
        },
        NoticeKind::Ejected { label: "l".into() },
        NoticeKind::NeedsUnlock {
            device: "d".into(),
            label: "l".into(),
        },
        NoticeKind::MountFailed {
            device: "d".into(),
            label: "l".into(),
            reason: "r".into(),
        },
        NoticeKind::UnlockFailed {
            device: "d".into(),
            label: "l".into(),
            reason: "r".into(),
        },
        NoticeKind::RememberFailed {
            label: "l".into(),
            reason: "r".into(),
        },
    ];
    let said: Vec<&str> = kinds
        .into_iter()
        .map(|k| match model::say(&notice(1, k), &[], None) {
            Said::Nothing => "nothing",
            Said::Toast(_) => "toast",
            Said::Unlock { .. } => "unlock",
            Said::UnlockFailed { .. } => "failed",
        })
        .collect();
    assert_eq!(said, ["nothing", "toast", "unlock", "toast", "failed", "toast"]);
}

#[test]
fn rows_offer_what_fits_the_volume() {
    let mut mounted = stick("/d/1", "a", true);
    assert_eq!(model::primary(&mounted), Some(Action::Open));
    assert!(model::can_eject(&mounted));
    mounted.busy = true;
    assert_eq!(model::primary(&mounted), None, "no second command while one runs");
    assert!(!model::can_eject(&mounted));
    assert_eq!(model::primary(&stick("/d/2", "b", false)), Some(Action::Mount));
    let l = locked("/d/3", "c");
    assert_eq!(model::primary(&l), Some(Action::Unlock));
    assert!(!model::can_eject(&l), "a locked container is unlocked first");
}

#[test]
fn the_detail_line_reads_like_the_board() {
    let d = stick("/d/1", "SANDISK", true);
    assert_eq!(
        model::detail_line(&d, Some((24 << 30, 29 << 30))),
        "usb · exfat · 24 GiB of 29 GiB free"
    );
    assert_eq!(
        model::detail_line(&locked("/d/2", "x"), None),
        "usb · luks · locked"
    );
    assert_eq!(
        model::detail_line(&stick("/d/3", "y", false), None),
        "usb · exfat · 29 GiB · not mounted"
    );
}

#[test]
fn never_mount_edits_the_list_by_uuid_in_lower_case() {
    let none: Vec<String> = vec![];
    assert_eq!(model::never_with(&none, "ABCD-1234", true), ["abcd-1234"]);
    let list = vec!["abcd-1234".to_string(), "ef".to_string()];
    assert_eq!(model::never_with(&list, "ABCD-1234", false), ["ef"]);
    assert_eq!(
        model::never_with(&list, "ABCD-1234", true),
        ["ef", "abcd-1234"],
        "no duplicate"
    );
    assert_eq!(
        model::never_with(&list, " ", true),
        ["abcd-1234", "ef"],
        "a blank is not a volume"
    );
}

#[test]
fn mounted_volumes_are_listed_first() {
    let devices = vec![
        stick("/d/2", "zeta", false),
        stick("/d/1", "beta", true),
        stick("/d/3", "alpha", true),
    ];
    let names: Vec<&str> = model::listed(&devices).iter().map(|d| d.label.as_str()).collect();
    assert_eq!(names, ["alpha", "beta", "zeta"]);
}

#[test]
fn a_mount_becomes_a_toast_that_leaves_by_itself_and_a_failure_stays() {
    let mut d = Devices::default();
    let devices = vec![stick("/d/1", "SANDISK", true)];
    let _ = d.set_state(state(
        devices.clone(),
        vec![notice(
            1,
            NoticeKind::Mounted {
                device: "/d/1".into(),
                label: "SANDISK".into(),
                mount_point: "/nonexistent".into(),
            },
        )],
    ));
    assert_eq!(
        d.toast.as_ref().map(|t| t.title.as_str()),
        Some("SANDISK mounted")
    );
    assert!(d.toast_mapped && d.wanted(&ctx()).iter().any(|s| s.key == "toast"));
    let since = d.toast_since.unwrap();
    let _ = d.update(Message::Tick(since + Duration::from_secs(3)), &ctx());
    assert!(d.toast.is_some(), "still there after 3 s");
    let _ = d.update(Message::Tick(since + Duration::from_secs(9)), &ctx());
    assert!(d.toast.is_none(), "gone after 8 s");

    // a failure stays until it is dismissed, however long
    let failed = notice(
        2,
        NoticeKind::MountFailed {
            device: "/d/1".into(),
            label: "SANDISK".into(),
            reason: "not authorized".into(),
        },
    );
    let _ = d.set_state(state(devices, vec![failed]));
    let since = d.toast_since.unwrap();
    let _ = d.update(Message::Tick(since + Duration::from_secs(600)), &ctx());
    assert_eq!(d.toast.as_ref().map(|t| t.tone), Some(Tone::Failed));
    let _ = d.update(Message::ToastDismiss, &ctx());
    assert!(d.toast.is_none());
}

#[test]
fn notices_already_seen_do_not_toast_again() {
    let mut d = Devices::default();
    let n = notice(1, NoticeKind::Ejected { label: "x".into() });
    let _ = d.set_state(state(vec![], vec![n.clone()]));
    let _ = d.update(Message::ToastDismiss, &ctx());
    let _ = d.set_state(state(vec![], vec![n]));
    assert!(d.toast.is_none() && d.queue.is_empty());
}

#[test]
fn a_locked_drive_opens_the_passphrase_dialog_and_queues_the_next() {
    let mut d = Devices::default();
    let devices = vec![locked("/d/1", "archive"), locked("/d/2", "photos")];
    let _ = d.set_state(state(
        devices.clone(),
        vec![
            notice(
                1,
                NoticeKind::NeedsUnlock {
                    device: "/d/1".into(),
                    label: "archive".into(),
                },
            ),
            notice(
                2,
                NoticeKind::NeedsUnlock {
                    device: "/d/2".into(),
                    label: "photos".into(),
                },
            ),
        ],
    ));
    let u = d.unlock.as_ref().expect("the first drive asks");
    assert_eq!((u.device.as_str(), u.remember), ("/d/1", true));
    assert_eq!(d.waiting_unlock.len(), 1);
    assert!(d.modal() && d.wanted(&ctx()).iter().any(|s| s.key == "main"));

    // typing, then a refusal from the service: the dialog says so and clears the field
    let _ = d.update(Message::Passphrase("wrong".into()), &ctx());
    assert_eq!(d.unlock.as_ref().unwrap().typed.as_str(), "wrong");
    let mut waiting = d.unlock.take().unwrap();
    waiting.waiting = true;
    d.unlock = Some(waiting);
    let mut notices = d.state.notices.clone();
    notices.push(notice(
        3,
        NoticeKind::UnlockFailed {
            device: "/d/1".into(),
            label: "archive".into(),
            reason: "wrong passphrase".into(),
        },
    ));
    let _ = d.set_state(state(devices, notices));
    let u = d.unlock.as_ref().unwrap();
    assert!(!u.waiting && u.typed.is_empty());
    assert_eq!(u.failed.as_deref(), Some("wrong passphrase"));

    // "not now" moves on to the next drive; unlocking it elsewhere closes its dialog
    let _ = d.update(Message::NotNow, &ctx());
    assert_eq!(d.unlock.as_ref().map(|u| u.device.as_str()), Some("/d/2"));
    let _ = d.set_state(state(vec![stick("/d/9", "photos", true)], vec![]));
    assert!(d.unlock.is_none(), "the container is gone: the dialog is done");
}

#[test]
fn a_half_typed_passphrase_does_not_survive_the_lock() {
    let mut d = Devices::default();
    let _ = d.set_state(state(
        vec![locked("/d/1", "archive")],
        vec![notice(
            1,
            NoticeKind::NeedsUnlock {
                device: "/d/1".into(),
                label: "archive".into(),
            },
        )],
    ));
    let _ = d.update(Message::Passphrase("correct horse".into()), &ctx());
    let mut locking = ctx();
    locking.locking = true;
    assert!(d.wanted(&locking).is_empty(), "nothing is drawn under the lock");
    let _ = d.event(&Event::Config, &locking);
    assert!(d.unlock.is_none() && !d.mapped && !d.list_open);
}

#[test]
fn the_list_follows_the_service_and_the_lock() {
    use crate::ipc::Call;
    let mut d = Devices::default();
    let checked = Call::new("devices", "toggle", &[]).check().unwrap();
    let mut locking = ctx();
    locking.locking = true;
    assert!(matches!(d.ipc(&checked, &locking), Answer::Done(Err(_), _)));
    assert!(!d.list_open);
    let _ = d.ipc(&checked, &ctx());
    assert!(d.list_open && d.wanted(&ctx()).iter().any(|s| s.key == "main"));
    let _ = d.set_state(state(
        vec![stick("/d/1", "a", true), stick("/d/2", "b", true)],
        vec![],
    ));
    d.step(5);
    assert_eq!(d.selected, 1, "the selection stays on a row");
    let _ = d.set_state(state(vec![stick("/d/1", "a", true)], vec![]));
    assert_eq!(d.selected, 0, "and follows the list when it shrinks");
}

#[test]
fn a_toast_that_shows_busy_holders_keeps_them_for_the_list() {
    let mut d = Devices::default();
    let devices = vec![stick("/d/1", "backup", true)];
    let n = notice(
        1,
        NoticeKind::EjectFailed {
            device: "/d/1".into(),
            label: "backup".into(),
            reason: "busy".into(),
            holders: vec![Holder {
                pid: 1,
                name: "kitty".into(),
            }],
        },
    );
    let _ = d.set_state(state(devices, vec![n]));
    assert_eq!(d.holders.get("/d/1").map(Vec::len), Some(1));
    let _ = d.update(Message::ToastShow, &ctx());
    assert!(d.list_open);
    // once it is unmounted nothing keeps it busy
    let _ = d.set_state(state(
        vec![stick("/d/1", "backup", false)],
        d.state.notices.clone(),
    ));
    assert!(d.holders.is_empty());
}

/// A drive that is plugged in goes in where another one was.
#[test]
fn a_held_eject_stays_with_its_drive_when_another_is_plugged_in() {
    let ctx = ctx();
    let with = |devices| Devices {
        state: state(devices, vec![]),
        ..Devices::default()
    };
    let one = with(vec![stick("/d/2", "zeta", true)]);
    let two = with(vec![stick("/d/1", "alpha", true), stick("/d/2", "zeta", true)]);
    let acts = |m: &Message| matches!(m, Message::Act(..));
    let list = |d| -> Element<'_, Message> { view::list_window(d, &ctx) };
    haiiro_iced::testing::press_stays(|| list(&one), || list(&two), acts);
    haiiro_iced::testing::press_stays(|| list(&two), || list(&one), acts);
}
