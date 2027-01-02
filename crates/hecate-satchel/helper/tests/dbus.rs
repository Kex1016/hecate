//! The helper on a private bus with a fake polkit: the source crosses as a file descriptor, each
//! verb asks polkit for its own action, a no from polkit touches nothing, and the errors come
//! back with names Satchel can tell apart.
//!
//! Skipped (and says so) where there is no `dbus-daemon`. Everything happens in a temporary
//! folder, so it also runs as a normal user.

use std::os::fd::AsFd;
use std::os::unix::ffi::OsStrExt;

use hecate_satchel_helper::client::{HelperProxy, Kind, kind};
use hecate_satchel_helper::names::*;
use hecate_satchel_helper::task::Change;
use hecate_satchel_helper::testing::rig;
use zbus::zvariant::Fd;
fn bytes(p: &std::path::Path) -> &[u8] {
    p.as_os_str().as_bytes()
}

#[test]
fn every_verb_asks_its_own_action_and_works() {
    zbus::block_on(async {
        let Some(r) = rig().await else { return };
        let t = tempfile::tempdir().unwrap();
        let base = t.path().canonicalize().unwrap();
        let src = base.join("src.txt");
        std::fs::write(&src, "over the bus").unwrap();
        let h = HelperProxy::new(&r.client).await.unwrap();

        let f = std::fs::File::open(&src).unwrap();
        let n = h
            .copy(bytes(&base), b"copy.txt", Fd::from(f.as_fd()), false)
            .await
            .unwrap();
        assert_eq!(n, 12);
        assert_eq!(
            std::fs::read_to_string(base.join("copy.txt")).unwrap(),
            "over the bus"
        );

        let f = std::fs::File::open(&src).unwrap();
        let e = h
            .copy(bytes(&base), b"copy.txt", Fd::from(f.as_fd()), false)
            .await
            .unwrap_err();
        assert_eq!(kind(&e), Kind::Exists);

        h.make_dir(bytes(&base), b"d", 0o750).await.unwrap();
        h.rename(
            bytes(&base),
            b"copy.txt",
            bytes(&base.join("d")),
            b"moved.txt",
            false,
        )
        .await
        .unwrap();
        assert!(base.join("d/moved.txt").exists());
        h.chmod(bytes(&base.join("d")), b"moved.txt", 0o600)
            .await
            .unwrap();
        let me = rustix_uid();
        h.chown(bytes(&base.join("d")), b"moved.txt", me, u32::MAX)
            .await
            .unwrap();
        assert_eq!(h.remove(bytes(&base), b"d").await.unwrap(), 2);
        assert!(!base.join("d").exists());

        let asked: Vec<String> = r.asked.lock().unwrap().iter().map(|(_, a)| a.clone()).collect();
        assert_eq!(
            asked,
            [
                ACTION_COPY,
                ACTION_COPY,
                ACTION_MKDIR,
                ACTION_RENAME,
                ACTION_CHMOD,
                ACTION_CHOWN,
                ACTION_DELETE
            ]
        );
        let me = r.client.unique_name().unwrap().to_string();
        assert!(r.asked.lock().unwrap().iter().all(|(who, _)| *who == me));
    });
}

#[test]
fn a_no_from_polkit_or_a_bad_path_touches_nothing() {
    zbus::block_on(async {
        let Some(r) = rig().await else { return };
        let t = tempfile::tempdir().unwrap();
        let base = t.path().canonicalize().unwrap();
        std::fs::write(base.join("keep"), "x").unwrap();
        let h = HelperProxy::new(&r.client).await.unwrap();

        r.deny.lock().unwrap().insert(ACTION_DELETE.into());
        let e = h.remove(bytes(&base), b"keep").await.unwrap_err();
        assert_eq!(kind(&e), Kind::NotAuthorized);
        assert!(base.join("keep").exists());

        // refused before polkit is even asked
        let before = r.asked.lock().unwrap().len();
        for (dir, name) in [
            (bytes(&base).to_vec(), b"..".to_vec()),
            (b"relative/dir".to_vec(), b"x".to_vec()),
            (format!("{}/../etc", base.display()).into_bytes(), b"x".to_vec()),
        ] {
            let e = h.make_dir(&dir, &name, 0o755).await.unwrap_err();
            assert_eq!(kind(&e), Kind::Refused, "{e}");
        }
        assert_eq!(r.asked.lock().unwrap().len(), before);

        // Nix's: refused after polkit, with the reason
        let e = h.make_dir(b"/nix/store", b"x", 0o755).await.unwrap_err();
        assert_eq!(kind(&e), Kind::Refused);
        assert!(e.to_string().contains("Nix store"), "{e}");
    });
}

#[test]
fn every_prompt_says_what_it_is_for() {
    zbus::block_on(async {
        let Some(r) = rig().await else { return };
        let t = tempfile::tempdir().unwrap();
        let base = t.path().canonicalize().unwrap();
        let src = base.join("src.txt");
        std::fs::write(&src, "x").unwrap();
        let h = HelperProxy::new(&r.client).await.unwrap();
        let last = || r.said.lock().unwrap().last().cloned().unwrap_or_default();
        let at = |name: &str| base.join(name).display().to_string();
        let dir = bytes(&base);

        let f = std::fs::File::open(&src).unwrap();
        h.copy(dir, b"a", Fd::from(f.as_fd()), false).await.unwrap();
        assert!(last().starts_with(&format!("Write “{}”", at("a"))), "{}", last());
        h.copy(dir, b"a", Fd::from(f.as_fd()), true).await.unwrap();
        assert!(
            last().starts_with(&format!("Replace “{}”", at("a"))),
            "{}",
            last()
        );
        h.make_dir(dir, b"d", 0o755).await.unwrap();
        assert!(last().contains(&at("d")), "{}", last());
        h.rename(dir, b"a", dir, b"b", false).await.unwrap();
        assert!(
            last().contains(&at("a")) && last().contains(&at("b")),
            "{}",
            last()
        );

        // what polkit refuses still said what it was for
        let deny = [ACTION_CHMOD, ACTION_CHOWN, ACTION_DELETE];
        r.deny.lock().unwrap().extend(deny.map(String::from));
        h.chmod(dir, b"b", 0o4755).await.unwrap_err();
        let said = last();
        assert!(
            said.contains(&at("b")) && said.contains("4755") && said.contains("setuid"),
            "{said}"
        );
        h.chown(dir, b"b", 0, u32::MAX).await.unwrap_err();
        assert!(
            last().contains(&at("b")) && last().contains("user 0"),
            "{}",
            last()
        );
        // a name can't rewrite the prompt
        h.remove(dir, "x\n\u{202e}y".as_bytes()).await.unwrap_err();
        let said = last();
        assert!(said.contains("x\\n\\u{202e}y"), "{said}");
        assert!(!said.contains(['\n', '\u{202e}']), "{said}");
    });
}

#[test]
fn a_name_as_long_as_names_get_is_copied() {
    zbus::block_on(async {
        let Some(r) = rig().await else { return };
        let t = tempfile::tempdir().unwrap();
        let base = t.path().canonicalize().unwrap();
        let src = base.join("src.txt");
        std::fs::write(&src, "x").unwrap();
        let h = HelperProxy::new(&r.client).await.unwrap();
        let name = "n".repeat(255);
        let f = std::fs::File::open(&src).unwrap();
        h.copy(bytes(&base), name.as_bytes(), Fd::from(f.as_fd()), false)
            .await
            .unwrap();
        assert_eq!(std::fs::read(base.join(name)).unwrap(), b"x");
    });
}

/// One prompt for a task, which names what it covers; anything else asks again.
#[test]
fn a_task_asks_once_and_covers_only_itself() {
    zbus::block_on(async {
        let Some(r) = rig().await else { return };
        let t = tempfile::tempdir().unwrap();
        let base = t.path().canonicalize().unwrap();
        for n in ["a", "b", "c"] {
            std::fs::write(base.join(n), "x").unwrap();
        }
        let asked = || r.asked.lock().unwrap().len();
        let dir = bytes(&base);
        let delete = |n: &str| Change::Delete { at: base.join(n) }.wire();
        let h = HelperProxy::new(&r.client).await.unwrap();

        h.begin(&[delete("a"), delete("b")]).await.unwrap();
        assert_eq!(asked(), 1);
        assert_eq!(r.asked.lock().unwrap()[0].1, ACTION_DELETE);
        let said = r.said.lock().unwrap()[0].clone();
        assert_eq!(
            said,
            format!(
                "Delete 2 things in “{}” for good as root, folders with everything in them. \
                 They are: “a” and “b”.",
                base.display()
            )
        );
        h.remove(dir, b"a").await.unwrap();
        assert_eq!(asked(), 1);

        // another program doesn't ride along, and neither does another change
        let other = zbus::connection::Builder::address(r.bus.address.as_str())
            .unwrap()
            .build()
            .await
            .unwrap();
        r.deny.lock().unwrap().extend(ACTIONS.map(String::from));
        let o = HelperProxy::new(&other).await.unwrap();
        for e in [
            o.remove(dir, b"b").await.unwrap_err(),
            h.remove(dir, b"c").await.unwrap_err(),
            h.chmod(dir, b"b", 0o600).await.unwrap_err(),
            h.make_dir(dir, b"d", 0o755).await.unwrap_err(),
            h.rename(dir, b"b", dir, b"z", false).await.unwrap_err(),
        ] {
            assert_eq!(kind(&e), Kind::NotAuthorized);
        }
        assert!(base.join("b").exists() && base.join("c").exists());

        // a no to the next task also ends this one
        h.begin(&[delete("c")]).await.unwrap_err();
        for n in [b"b", b"c"] {
            let e = h.remove(dir, n).await.unwrap_err();
            assert_eq!(kind(&e), Kind::NotAuthorized);
        }
        assert!(base.join("b").exists() && base.join("c").exists());
    });
}

/// What a hostile caller puts in its list is in the prompt, or there is no prompt.
#[test]
fn a_list_can_not_hide_its_worst_entry() {
    zbus::block_on(async {
        let Some(r) = rig().await else { return };
        r.deny.lock().unwrap().extend(ACTIONS.map(String::from));
        let h = HelperProxy::new(&r.client).await.unwrap();
        let some = |dir: &str, n: usize| (0..n).map(|i| format!("{dir}/{i}")).collect::<Vec<_>>();
        let long: Vec<_> = (0..9).map(|i| format!("/etc/{i}{}", "x".repeat(200))).collect();
        let delete = |at: &String| Change::Delete { at: at.into() };
        let own = |at: &String| Change::Chown {
            at: at.into(),
            uid: 1000,
            gid: u32::MAX,
        };
        let put = |at: &String| Change::Write {
            to: at.into(),
            replace: true,
        };
        for (paths, worst) in [
            (some("/srv/old", 4), "/home"),
            (some("/srv/old", 1000), "/home"),
            (some("/etc", 5), "/etc/shadow"),
            (some("/etc", 1000), "/etc/shadow"),
            (some("/home", 1000), "/home/someone"),
            (some("/", 1000), "/usr"),
            (some("/data/app", 1000), "/data/app/db"),
            (some("/srv/home", 1000), "/srv/home/someone"),
            (some("/srv/old", 1000), "/srv/old/etc"),
            (long, "/etc/shadow"),
        ] {
            let paths: Vec<_> = paths.into_iter().chain([worst.to_owned()]).collect();
            let name = worst.rsplit('/').next().unwrap();
            for (kind, wire) in [
                (
                    "delete",
                    paths.iter().map(|p| delete(p).wire()).collect::<Vec<_>>(),
                ),
                ("chown", paths.iter().map(|p| own(p).wire()).collect()),
                ("write", paths.iter().map(|p| put(p).wire()).collect()),
            ] {
                r.said.lock().unwrap().clear();
                h.begin(&wire).await.unwrap_err();
                let said = r.said.lock().unwrap().join("");
                assert!(
                    said.is_empty() || said.contains(&format!("{name}”")),
                    "{kind}: {said}"
                );
                assert!(said.chars().count() <= 2000, "{kind}: {said}");
            }
        }
        // which one a program runs as its owner from
        let mut modes: Vec<_> = some("/srv/old", 5)
            .iter()
            .map(|at| Change::Chmod {
                at: at.into(),
                mode: 0o644,
            })
            .collect();
        modes.push(Change::Chmod {
            at: "/srv/old/shell".into(),
            mode: 0o4755,
        });
        r.said.lock().unwrap().clear();
        let wire: Vec<_> = modes.iter().map(Change::wire).collect();
        h.begin(&wire).await.unwrap_err();
        let said = r.said.lock().unwrap().join("");
        assert!(
            said.contains("To 4755 (setuid: a program runs as its owner): “shell”;"),
            "{said}"
        );
    });
}

/// Gone while its prompt was open: the yes that comes after is nobody's.
#[test]
fn a_caller_that_left_before_the_yes_has_no_task() {
    zbus::block_on(async {
        let Some(r) = rig().await else { return };
        let caller = zbus::connection::Builder::address(r.bus.address.as_str())
            .unwrap()
            .build()
            .await
            .unwrap();
        let h = HelperProxy::new(&caller).await.unwrap();
        let leaves = caller.clone();
        *r.during.lock().unwrap() = Some(Box::new(move || {
            let _ = zbus::block_on(leaves.clone().close());
            std::thread::sleep(std::time::Duration::from_millis(200));
        }));
        let change = Change::Delete {
            at: "/tmp/nothing".into(),
        };
        // not waited for: its connection is gone before an answer comes
        std::thread::spawn(move || zbus::block_on(async { h.begin(&[change.wire()]).await }));
        while r.said.lock().unwrap().is_empty() {
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        for _ in 0..200 {
            if r.idle.expired(std::time::Duration::ZERO) {
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        panic!("the task of a caller that left stayed");
    });
}

/// A task may wait for its user, so the helper stays; it goes once the caller did.
#[test]
fn a_task_lasts_as_long_as_its_caller() {
    zbus::block_on(async {
        let Some(r) = rig().await else { return };
        let caller = zbus::connection::Builder::address(r.bus.address.as_str())
            .unwrap()
            .build()
            .await
            .unwrap();
        let h = HelperProxy::new(&caller).await.unwrap();
        let change = Change::Delete {
            at: "/tmp/nothing".into(),
        };
        h.begin(&[change.wire()]).await.unwrap();
        assert!(!r.idle.expired(std::time::Duration::ZERO));
        drop(h);
        caller.close().await.unwrap();
        for _ in 0..200 {
            if r.idle.expired(std::time::Duration::ZERO) {
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        panic!("the task outlived its caller");
    });
}

fn rustix_uid() -> u32 {
    // SAFETY: geteuid has no preconditions.
    unsafe extern "C" {
        fn geteuid() -> u32;
    }
    unsafe { geteuid() }
}
