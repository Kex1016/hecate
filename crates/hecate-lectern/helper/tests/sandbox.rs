//! What a file that took the reader over could still do. The test starts itself again, that
//! process locks itself down with the helper's own code, tries, and says how it went.

use std::ffi::CString;
use std::io::Write;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::process::ExitStatusExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::ptr::null_mut;

use hecate_lectern_helper::sandbox;

const MEMORY: u64 = 512 << 20;

fn main() {
    let args: Vec<String> = std::env::args().collect();
    match args.get(1).map(String::as_str) {
        Some("probe") => probe(Path::new(&args[2])),
        Some("abort") => {
            sandbox::lock_down(&[], MEMORY).expect("lock down");
            std::process::abort();
        }
        // whatever cargo passes to a test
        _ => {
            the_reader_can_only_read_what_it_was_given();
            a_crash_ends_the_process();
            println!("sandbox: ok");
        }
    }
}

/// Every line the locked process says is `<what> <errno>`, 0 when it worked.
fn the_reader_can_only_read_what_it_was_given() {
    let dir = tempfile::tempdir().unwrap();
    let fonts = dir.path().canonicalize().unwrap().join("fonts");
    std::fs::create_dir(&fonts).unwrap();
    std::fs::write(fonts.join("a.ttf"), "font").unwrap();
    std::fs::write(fonts.with_file_name("secret"), "secret").unwrap();
    std::os::unix::fs::symlink(fonts.with_file_name("secret"), fonts.join("link.ttf")).unwrap();
    let out = Command::new(std::env::current_exe().unwrap())
        .arg("probe")
        .arg(&fonts)
        .stderr(Stdio::inherit())
        .output()
        .unwrap();
    let said = String::from_utf8(out.stdout).unwrap();
    assert!(out.status.success(), "{:?}\n{said}", out.status);
    let result = |what: &str| -> i32 {
        let line = said.lines().find_map(|l| l.strip_prefix(what)?.strip_prefix(' '));
        line.unwrap_or_else(|| panic!("nothing about {what}:\n{said}"))
            .parse()
            .unwrap()
    };
    for allowed in ["read-font", "list-fonts", "map"] {
        assert_eq!(result(allowed), 0, "{allowed}\n{said}");
    }
    let denied = [
        "read-passwd",
        "read-secret",
        "read-link",
        "read-environ",
        "list-root",
        "write-font",
        "create",
        "delete",
        "tcp",
        "udp",
        "unix",
        "socketpair",
        "fork",
        "exec",
        "kill-parent",
        "map-code",
        "protect-code",
        "map-too-much",
        "more-memory",
        "ptrace",
        "io-uring",
        "user-namespace",
        "bpf",
        "memfd",
    ];
    for denied in denied {
        assert!(
            matches!(result(denied), libc::EPERM | libc::EACCES | libc::ENOMEM),
            "{denied}\n{said}"
        );
    }
    assert_eq!(said.lines().count(), denied.len() + 3, "{said}");
    assert_eq!(
        std::fs::read_dir(&fonts).unwrap().count(),
        2,
        "nothing made or deleted"
    );
}

fn a_crash_ends_the_process() {
    let status = Command::new(std::env::current_exe().unwrap())
        .arg("abort")
        .status()
        .unwrap();
    assert_eq!(status.signal(), Some(libc::SIGABRT));
}

fn probe(fonts: &Path) {
    let path = |p: &Path| CString::new(p.as_os_str().as_bytes()).unwrap();
    let parent = std::os::unix::process::parent_id() as i32;
    sandbox::lock_down(&[fonts.to_path_buf(), PathBuf::from("/no/such/fonts")], MEMORY).expect("lock down");
    let mut out = std::io::stdout();
    let mut say = |what: &str, result: i64| {
        let errno = if result < 0 {
            std::io::Error::last_os_error().raw_os_error().unwrap()
        } else {
            0
        };
        writeln!(out, "{what} {errno}").unwrap();
    };
    let open = |p: PathBuf, flags| {
        let p = path(&p);
        // SAFETY: a plain system call with a valid string.
        i64::from(unsafe { libc::open(p.as_ptr(), flags, 0o600) })
    };
    let read = libc::O_RDONLY;
    say("read-font", open(fonts.join("a.ttf"), read));
    say("list-fonts", open(fonts.into(), read | libc::O_DIRECTORY));
    say("read-passwd", open("/etc/passwd".into(), read));
    say("read-secret", open(fonts.with_file_name("secret"), read));
    say("read-link", open(fonts.join("link.ttf"), read));
    say("read-environ", open("/proc/self/environ".into(), read));
    say("list-root", open("/".into(), read | libc::O_DIRECTORY));
    say("write-font", open(fonts.join("a.ttf"), libc::O_RDWR));
    say("create", open(fonts.join("new"), libc::O_WRONLY | libc::O_CREAT));
    let font = path(&fonts.join("a.ttf"));
    let true_program = path(Path::new("/bin/sh"));
    let (exec, rw) = (
        libc::PROT_READ | libc::PROT_EXEC,
        libc::PROT_READ | libc::PROT_WRITE,
    );
    let map = |size: usize, access| {
        // SAFETY: a new mapping that nothing uses.
        unsafe {
            libc::mmap(
                null_mut(),
                size,
                access,
                libc::MAP_PRIVATE | libc::MAP_ANONYMOUS,
                -1,
                0,
            )
        }
    };
    // SAFETY: plain system calls. All but the mappings are expected to fail, and none of them
    // would harm this process if they didn't.
    unsafe {
        say("delete", libc::unlink(font.as_ptr()).into());
        say("tcp", libc::socket(libc::AF_INET, libc::SOCK_STREAM, 0).into());
        say("udp", libc::socket(libc::AF_INET6, libc::SOCK_DGRAM, 0).into());
        say("unix", libc::socket(libc::AF_UNIX, libc::SOCK_STREAM, 0).into());
        let mut pair = [0; 2];
        say(
            "socketpair",
            libc::socketpair(libc::AF_UNIX, libc::SOCK_STREAM, 0, pair.as_mut_ptr()).into(),
        );
        say("fork", libc::syscall(libc::SYS_clone, libc::SIGCHLD, 0, 0, 0, 0));
        let args = [true_program.as_ptr(), std::ptr::null()];
        say("exec", libc::execv(true_program.as_ptr(), args.as_ptr()).into());
        say("kill-parent", libc::kill(parent, 0).into());
        say("map", map(4096, rw) as i64);
        say("map-code", map(4096, exec) as i64);
        say("protect-code", libc::mprotect(map(4096, rw), 4096, exec).into());
        say("map-too-much", map(MEMORY as usize, rw) as i64);
        let more = libc::rlimit {
            rlim_cur: libc::RLIM_INFINITY,
            rlim_max: libc::RLIM_INFINITY,
        };
        say("more-memory", libc::setrlimit(libc::RLIMIT_AS, &more).into());
        say("ptrace", libc::ptrace(libc::PTRACE_ATTACH, parent, 0, 0));
        say("io-uring", libc::syscall(libc::SYS_io_uring_setup, 1, 0));
        say("user-namespace", libc::unshare(libc::CLONE_NEWUSER).into());
        say("bpf", libc::syscall(libc::SYS_bpf, 0, 0, 0));
        say("memfd", libc::syscall(libc::SYS_memfd_create, c"x".as_ptr(), 0));
    }
}
