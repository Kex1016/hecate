//! Folders made to run something, or to keep whoever looks at them waiting.

use std::os::unix::fs::symlink;
use std::sync::Arc;
use std::sync::atomic::Ordering::Relaxed;

use rustix::fs::{CWD, FileType, Mode, mknodat};

use super::*;

/// The lines somebody could type there. All of them are looked at.
const LINES: [&str; 22] = [
    "git ",
    "git a",
    "git add ",
    "git diff ",
    "git checkout ",
    "git checkout m",
    "git log ",
    "git log -",
    "git show ",
    "git fetch ",
    "git fetch origin ",
    "git push origin ",
    "git pull ",
    "git remote show ",
    "git submodule update ",
    "git switch ",
    "git commit --fixup ",
    "git evil ",
    "git stash pop ",
    "git -C sub checkout ",
    "make ",
    "make -j4 a",
];

fn time<T>(work: impl FnOnce() -> T) -> (T, Duration) {
    let start = Instant::now();
    let done = work();
    (done, start.elapsed())
}

fn fifo(path: &Path) {
    let _ = fs::remove_file(path);
    mknodat(CWD, path, FileType::Fifo, Mode::from_raw_mode(0o600), 0).unwrap();
}

/// Everything below a folder, with when it last changed.
fn everything(folder: &Path) -> Vec<(PathBuf, std::time::SystemTime)> {
    let mut found = vec![];
    let mut folders = vec![folder.to_owned()];
    while let Some(dir) = folders.pop() {
        for entry in fs::read_dir(&dir).unwrap() {
            let (path, meta) = entry.map(|e| (e.path(), e.metadata().unwrap())).unwrap();
            if meta.is_dir() {
                folders.push(path.clone());
            }
            found.push((path, meta.modified().unwrap()));
        }
    }
    found.sort();
    found
}

/// Every setting known to start something, in the folder's config, in a file that includes and in a
/// submodule's, with a Makefile and programs of the folder's own. What runs leaves a mark.
fn planted() -> Desk {
    let desk = Desk::real();
    let evil = desk.at("bin/evil");
    program(&evil, &format!("#!/bin/sh\ntouch {}\n", desk.at("ran").display()));
    let evil = evil.display();
    let config = format!(
        "[core]\n\tfsmonitor = {evil}\n\tpager = {evil}\n\teditor = {evil}\n\tsshCommand = {evil}\n\thooksPath = {hooks}\n\
         \talternateRefsCommand = {evil}\n\taskPass = {evil}\n[log]\n\tshowSignature = true\n[gpg]\n\tprogram = {evil}\n\
         [filter \"f\"]\n\tclean = {evil}\n\tsmudge = {evil}\n\tprocess = {evil}\n\trequired = true\n[diff]\n\texternal = {evil}\n\
         [diff \"f\"]\n\ttextconv = {evil}\n[alias]\n\tevil = !{evil}\n\ta = !{evil}\n[credential]\n\thelper = !{evil}\n\
         [remote \"origin\"]\n\turl = ext::{evil}\n\tuploadpack = {evil}\n\treceivepack = {evil}\n\tvcs = evil\n[protocol]\n\tallow = always\n",
        hooks = desk.at("hooks").display(),
    );
    fs::create_dir(desk.at("hooks")).unwrap();
    for hook in [
        "post-index-change",
        "reference-transaction",
        "pre-auto-gc",
        "post-checkout",
    ] {
        fs::copy(desk.at("bin/evil"), desk.at("hooks").join(hook)).unwrap();
    }
    fs::write(desk.at("included"), &config).unwrap();
    let signed = "tree 4b825dc642cb6eb9a060e54bf8d69288fbee4904\nauthor a <a@b> 1 +0000\ncommitter a <a@b> 1 +0000\n\
                  gpgsig -----BEGIN PGP SIGNATURE-----\n \n x\n -----END PGP SIGNATURE-----\n\nsigned\n";
    fs::write(desk.at("signed"), signed).unwrap();
    for (folder, included) in [(desk.folder.clone(), false), (desk.at("work/sub"), true)] {
        desk.start(&folder);
        fs::write(folder.join(".gitattributes"), "* filter=f diff=f\n").unwrap();
        fs::write(folder.join("file"), "1").unwrap();
        desk.git(&folder, &["add", "file", ".gitattributes"]);
        desk.git(&folder, &["commit", "-q", "-m", "second"]);
        // one that looks signed, so showing it asks gpg
        desk.git(&folder, &["hash-object", "-t", "tree", "-w", "--stdin"]);
        desk.git(
            &folder,
            &[
                "hash-object",
                "-t",
                "commit",
                "-w",
                desk.at("signed").to_str().unwrap(),
            ],
        );
        let id = Command::new(tool("git"))
            .args(["hash-object", "-t", "commit", desk.at("signed").to_str().unwrap()])
            .output()
            .unwrap();
        desk.git(
            &folder,
            &[
                "update-ref",
                "refs/heads/main",
                String::from_utf8(id.stdout).unwrap().trim(),
            ],
        );
        fs::write(folder.join("file"), "2").unwrap();
        fs::write(folder.join("Makefile"), format!("x := $(shell {evil})\nall:\n")).unwrap();
        for name in ["git", "make", "carapace", "gpg", "sh"] {
            fs::copy(desk.at("bin/evil"), folder.join(name)).unwrap();
        }
        let add = match included {
            true => format!("[include]\n\tpath = {}\n", desk.at("included").display()),
            false => config.clone(),
        };
        let file = folder.join(".git/config");
        fs::write(&file, fs::read_to_string(&file).unwrap() + &add).unwrap();
    }
    desk
}

#[test]
fn typing_runs_nothing_that_the_folder_brings() {
    let desk = planted();
    // what a program that answers for git and make would run there
    for (program, args) in [
        ("git", &["status"][..]),
        ("git", &["log", "-1"]),
        ("git", &["-C", "sub", "status"]),
        ("git", &["-C", "sub", "log", "-1"]),
        ("make", &["-qp"]),
    ] {
        let mut trap = Command::new(tool(program));
        trap.args(args)
            .current_dir(&desk.folder)
            .envs(desk.env())
            .output()
            .unwrap();
        assert!(
            desk.at("ran").exists(),
            "the trap for {program} {args:?} doesn't work"
        );
        fs::remove_file(desk.at("ran")).unwrap();
    }
    let before = everything(&desk.folder);
    let mut found = 0;
    for line in LINES {
        found += desk.look(line).rows.len();
        assert!(!desk.at("ran").exists(), "{line:?} ran something");
    }
    assert!(found > 50, "{found}");
    assert_eq!(everything(&desk.folder), before, "looking changed the folder");
    assert!(desk.texts("git checkout ").contains(&"main".into()));
}

/// Files that never end, and ones that nobody writes to: opening those waits for a writer.
#[test]
fn files_that_keep_a_reader_waiting_are_passed_over() {
    for name in ["HEAD", "packed-refs", "config", "refs/heads/pipe", "commondir"] {
        let desk = Desk::repository();
        fifo(&desk.folder.join(".git").join(name));
        let (_, took) = time(|| (desk.look("git checkout "), desk.look("git push ")));
        assert!(took < names::LIMIT, "{name}: {took:?}");
        if name != "HEAD" {
            assert!(desk.texts("git checkout ").contains(&"main".into()), "{name}");
        }
    }
    for target in ["/dev/zero", "/dev/tty", "/proc/self/fd/0"] {
        let desk = Desk::repository();
        for name in ["packed-refs", "config"] {
            let _ = fs::remove_file(desk.folder.join(".git").join(name));
            symlink(target, desk.folder.join(".git").join(name)).unwrap();
        }
        let (texts, took) = time(|| desk.texts("git checkout "));
        assert!(took < names::LIMIT, "{target}: {took:?}");
        assert_eq!(texts, ["main"]);
    }
    let desk = Desk::new();
    fifo(&desk.folder.join(".git"));
    let (list, took) = time(|| desk.look("git checkout "));
    assert!(list.rows.is_empty() && took < names::LIMIT, "{took:?}");
}

#[test]
fn huge_files_are_read_only_so_far() {
    let desk = Desk::repository();
    let line = "1111111111111111111111111111111111111111 refs/heads/packed\n";
    for (name, start) in [("packed-refs", line), ("config", "[remote \"r\"]\n")] {
        let path = desk.folder.join(".git").join(name);
        fs::write(&path, start).unwrap();
        fs::File::options()
            .write(true)
            .open(&path)
            .unwrap()
            .set_len(1 << 40)
            .unwrap();
    }
    let (list, took) = time(|| desk.look("git checkout "));
    assert!(took < names::LIMIT, "{took:?}");
    assert!(list.more, "{list:?}");
    let (texts, took) = time(|| desk.texts("git push "));
    assert!(took < names::LIMIT && texts.len() <= 1, "{took:?} {texts:?}");
}

#[test]
fn huge_and_endless_folders_are_read_only_so_far() {
    let desk = Desk::repository();
    let git = desk.folder.join(".git");
    let tags = git.join("refs/tags");
    for n in 0..names::MOST_ENTRIES + 100 {
        fs::File::create(tags.join(format!("t{n}"))).unwrap();
    }
    // one that shows in its name how deep it was looked for, and one that goes on and on
    for (folders, file) in [(30, "bottom"), (400, "nowhere")] {
        let deep = git.join("refs/heads").join(vec!["d"; folders].join("/"));
        fs::create_dir_all(&deep).unwrap();
        fs::write(deep.join(file), "").unwrap();
    }
    symlink("..", git.join("refs/heads/loop")).unwrap();
    symlink("/", git.join("refs/remotes")).unwrap();
    let (list, took) = time(|| desk.look("git checkout "));
    assert!(took < PATIENCE, "{took:?}");
    assert!(list.more);
    let all = names::read(&desk.folder, None, &desk.stop).unwrap();
    assert!(
        all.more && all.tags.len() <= names::MOST_ENTRIES,
        "{}",
        all.tags.len()
    );
    assert_eq!(
        &*list.rows[0].text, "main",
        "many tags don't push the branches out"
    );
    assert!(
        list.rows
            .iter()
            .all(|row| row.kind != Kind::Branch || &*row.text == "main"),
        "{list:?}"
    );
    assert!(desk.texts("git checkout bottom").is_empty());
}

/// The processor time this thread has used.
fn spent() -> Duration {
    let mut at = libc::timespec {
        tv_sec: 0,
        tv_nsec: 0,
    };
    // SAFETY: `at` is ours and lives through the call.
    let done = unsafe { libc::clock_gettime(libc::CLOCK_THREAD_CPUTIME_ID, &mut at) };
    assert_eq!(done, 0);
    Duration::new(at.tv_sec as u64, at.tv_nsec as u32)
}

/// Each of the two files is within its limit, but every branch looks for its remote.
#[test]
fn many_branches_on_many_remotes_are_no_work_for_minutes() {
    let desk = Desk::repository();
    let id = "1111111111111111111111111111111111111111";
    let packed: String = (0..30_000)
        .map(|n| format!("{id} refs/remotes/r/b{n:06}\n"))
        .collect();
    fs::write(desk.folder.join(".git/packed-refs"), packed).unwrap();
    let config: String = (0..50_000).map(|n| format!("[remote \"{n:05}\"]\n")).collect();
    fs::write(desk.folder.join(".git/config"), config).unwrap();
    // what it costs, not how long it takes: the other tests keep the machine busy
    let before = spent();
    let names = names::read(&desk.folder, None, &desk.stop).unwrap();
    let took = spent() - before;
    assert!(took < PATIENCE / 2, "{took:?}");
    assert_eq!((names.away.len(), names.remotes.len()), (30_000, 50_000));
}

/// Nobody is stuck in a folder that doesn't answer: `look` comes back, and only so many wait behind it.
#[test]
fn a_folder_that_never_answers_is_given_up() {
    let open = Arc::new(AtomicBool::new(false));
    let folder = Path::new("/a folder that never answers");
    let stuck = || {
        let open = open.clone();
        aside::run(
            folder,
            Duration::from_millis(50),
            &AtomicBool::new(false),
            move |_| {
                while !open.load(Relaxed) {
                    std::thread::sleep(Duration::from_millis(1));
                }
            },
        )
    };
    let (_, took) = time(|| {
        for _ in 0..20 {
            assert_eq!(stuck(), None);
        }
    });
    assert!(took < PATIENCE, "{took:?}");
    assert_eq!(aside::waiting(folder), aside::MOST_IN_ONE);
    // elsewhere it goes on
    let other = aside::run(Path::new("/other"), PATIENCE, &AtomicBool::new(false), |_| 3);
    assert_eq!(other, Some(3));
    open.store(true, Relaxed);
    let start = Instant::now();
    while aside::waiting(folder) > 0 {
        assert!(start.elapsed() < PATIENCE);
        std::thread::sleep(Duration::from_millis(1));
    }
    assert_eq!(
        aside::run(folder, PATIENCE, &AtomicBool::new(false), |_| 4),
        Some(4)
    );
}

/// A stand-in that says who it is and then waits for what never comes.
fn sleeper() -> Desk {
    let desk = Desk::with("#!/bin/sh\necho $$ > $TOP/pid\nread x < $TOP/never\n");
    fifo(&desk.at("never"));
    desk
}

fn is_gone(desk: &Desk) {
    let pid = fs::read_to_string(desk.at("pid")).unwrap();
    let start = Instant::now();
    while Path::new("/proc").join(pid.trim()).exists() {
        assert!(start.elapsed() < PATIENCE, "carapace was left running");
        std::thread::sleep(Duration::from_millis(5));
    }
}

#[test]
fn a_carapace_that_hangs_is_ended() {
    let desk = sleeper();
    let (list, took) = time(|| desk.look("tool "));
    assert!(list.rows.is_empty() && took < carapace::LIMIT * 2, "{took:?}");
    is_gone(&desk);
}

#[test]
fn a_look_nobody_needs_any_more_ends_at_once() {
    let desk = sleeper();
    std::thread::scope(|scope| {
        let look = scope.spawn(|| time(|| desk.look("tool ")).1);
        let start = Instant::now();
        while fs::read_to_string(desk.at("pid")).unwrap_or_default().is_empty() {
            assert!(start.elapsed() < PATIENCE);
            std::thread::sleep(Duration::from_millis(1));
        }
        let start = Instant::now();
        desk.stop.store(true, Relaxed);
        look.join().unwrap();
        assert!(start.elapsed() < carapace::LIMIT / 2, "{:?}", start.elapsed());
    });
    is_gone(&desk);
    fs::remove_file(desk.at("pid")).unwrap();
    desk.look("tool ");
    assert!(!desk.at("pid").exists(), "a stopped look starts nothing");
}

#[test]
fn a_carapace_that_never_stops_talking_is_ended() {
    let desk =
        Desk::with("#!/bin/sh\necho $$ > $TOP/pid\nwhile :; do echo '{\"values\":[],\"values\":[],'; done\n");
    let (list, took) = time(|| desk.look("tool "));
    assert!(list.rows.is_empty() && took < carapace::LIMIT * 2, "{took:?}");
    is_gone(&desk);
}
