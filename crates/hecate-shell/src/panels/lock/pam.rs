//! PAM for the lock, in a helper process.
//!
//! The shell runs `hecate-shell pam-helper <service> <user> [<confdir>]` (itself) for each
//! conversation and talks to it over its stdin and stdout, which the helper moves to fds of
//! its own before any PAM module runs ([`Pipe::take_stdio`]). The helper calls
//! `pam_authenticate` and relays the conversation; the shell answers prompts with what was
//! typed. Why a process and not a thread:
//! - a conversation can be ended at once by killing it (the fingerprint conversation blocks in
//!   `pam_authenticate` until a finger or a timeout, and must stop when a password is typed);
//! - a PAM module that crashes takes the helper down, not the lock (a dead lock client leaves
//!   the session locked with nothing to type into);
//! - the password lives in the helper only for one conversation, in a process that is not
//!   dumpable, and the shell's copy is zeroed as soon as it is written to the pipe.
//!
//! The bindings are our own (a dozen lines of `extern "C"`): the plan named the `pam-client`
//! crate, but its `pam-sys` runs bindgen at build time (libclang in every Nix build of the
//! shell) and has no `pam_start_confdir`, which the fingerprint service needs off NixOS.

use std::ffi::{CStr, CString, c_char, c_int, c_void};
use std::fs::File;
use std::io::{Read, Write};
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd, RawFd};
use std::path::{Path, PathBuf};
use std::process::Stdio;

use futures::StreamExt;
use tokio::io::{AsyncReadExt, AsyncWriteExt};

use super::auth::{Backend, Conversation, Event, Outcome};
use super::secret::Secret;

/// The subcommand that runs the helper.
pub const HELPER_ARG: &str = "pam-helper";
/// The service the lock uses when `/etc/pam.d/hecate-shell` exists (the NixOS module adds it),
/// else `login`, as Quickshell's `PamContext` did.
pub const SERVICE: &str = "hecate-shell";
/// The fingerprint service, when `/etc/pam.d/hecate-shell-fingerprint` exists.
pub const FINGER_SERVICE: &str = "hecate-shell-fingerprint";
/// Overrides the password service (tests, other distributions).
pub const SERVICE_ENV: &str = "HECATE_SHELL_PAM_SERVICE";

/// A frame on the pipe: a tag byte, a little-endian u32 length, the bytes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum Tag {
    /// helper → shell: a secret prompt (PAM_PROMPT_ECHO_OFF).
    Secret = b'P',
    /// helper → shell: a visible prompt (PAM_PROMPT_ECHO_ON).
    Visible = b'V',
    Info = b'I',
    Error = b'E',
    /// helper → shell: authenticated.
    Success = b'S',
    /// helper → shell: not authenticated, with PAM's reason.
    Failure = b'F',
    /// shell → helper: the answer to the last prompt.
    Answer = b'A',
    /// shell → helper: no answer (the conversation fails).
    NoAnswer = b'X',
}

impl Tag {
    fn from(b: u8) -> Option<Tag> {
        Some(match b {
            b'P' => Tag::Secret,
            b'V' => Tag::Visible,
            b'I' => Tag::Info,
            b'E' => Tag::Error,
            b'S' => Tag::Success,
            b'F' => Tag::Failure,
            b'A' => Tag::Answer,
            b'X' => Tag::NoAnswer,
            _ => return None,
        })
    }
}

/// The longest frame either side accepts.
const MAX_FRAME: usize = 64 * 1024;

pub fn encode(tag: Tag, payload: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(5 + payload.len());
    out.push(tag as u8);
    out.extend_from_slice(&(payload.len() as u32).to_le_bytes());
    out.extend_from_slice(payload);
    out
}

/// The PAM service for passwords: `$HECATE_SHELL_PAM_SERVICE`, else `hecate-shell` when the
/// system has it, else `login`.
pub fn password_service() -> String {
    if let Ok(s) = std::env::var(SERVICE_ENV)
        && !s.is_empty()
    {
        return s;
    }
    if Path::new("/etc/pam.d").join(SERVICE).exists() {
        SERVICE.into()
    } else {
        "login".into()
    }
}

/// The fingerprint service and its directory: the system's `hecate-shell-fingerprint`, else
/// the shell's own `scripts/pam/fprintd.conf` when it sits somewhere only root can change (the Nix
/// store). `None`: no fingerprint unlock.
pub fn finger_service() -> Option<(String, Option<PathBuf>)> {
    if Path::new("/etc/pam.d").join(FINGER_SERVICE).exists() {
        return Some((FINGER_SERVICE.into(), None));
    }
    let file = crate::scripts::path("pam/fprintd.conf");
    let dir = file.parent()?.to_path_buf();
    trusted(&dir).then_some(())?;
    trusted(&file).then_some(())?;
    Some(("fprintd.conf".into(), Some(dir)))
}

/// Owned by root and not writable by anyone else: a PAM config the user can't swap for
/// `pam_permit`.
fn trusted(path: &Path) -> bool {
    use std::os::unix::fs::MetadataExt;
    let Ok(meta) = std::fs::metadata(path) else {
        return false;
    };
    meta.uid() == 0 && meta.mode() & 0o022 == 0
}

/// The PAM backend: one helper process per conversation.
pub struct Pam {
    pub service: String,
    pub confdir: Option<PathBuf>,
    /// The helper binary (this one, unless a test says otherwise).
    pub helper: PathBuf,
}

impl Pam {
    pub fn new(service: String, confdir: Option<PathBuf>) -> Pam {
        let helper = std::env::current_exe().unwrap_or_else(|_| PathBuf::from("/proc/self/exe"));
        Pam {
            service,
            confdir,
            helper,
        }
    }
}

impl Backend for Pam {
    fn start(&self, user: &str) -> Conversation {
        let (events_tx, events_rx) = futures::channel::mpsc::unbounded::<Event>();
        let (answers_tx, answers_rx) = futures::channel::mpsc::unbounded::<Option<Secret>>();
        let mut cmd = tokio::process::Command::new(&self.helper);
        cmd.arg(HELPER_ARG).arg(&self.service).arg(user);
        if let Some(dir) = &self.confdir {
            cmd.arg(dir);
        }
        cmd.stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit())
            .kill_on_drop(true);
        crate::services::hub::runtime().spawn(converse(cmd, events_tx, answers_rx));
        Conversation {
            events: Box::pin(events_rx),
            answers: answers_tx,
        }
    }
}

/// The shell's side of one helper: frames in become events, answers go out. Ends (and kills
/// the helper) when the outcome is in or the lock drops the conversation.
async fn converse(
    mut cmd: tokio::process::Command,
    events: futures::channel::mpsc::UnboundedSender<Event>,
    mut answers: futures::channel::mpsc::UnboundedReceiver<Option<Secret>>,
) {
    let fail = |why: String| {
        let _ = events.unbounded_send(Event::Done(Outcome::Failure(why)));
    };
    let mut child = match cmd.spawn() {
        Ok(c) => c,
        Err(e) => {
            tracing::warn!("lock: the PAM helper did not start: {e}");
            return fail(String::new());
        }
    };
    let (Some(mut stdin), Some(mut stdout)) = (child.stdin.take(), child.stdout.take()) else {
        return fail(String::new());
    };
    loop {
        tokio::select! {
            frame = read_frame(&mut stdout) => {
                let Some((tag, payload)) = frame else {
                    tracing::warn!("lock: the PAM helper quit without an answer");
                    return fail(String::new());
                };
                let text = String::from_utf8_lossy(&payload).into_owned();
                let event = match tag {
                    Tag::Secret => Event::Prompt { text, secret: true },
                    Tag::Visible => Event::Prompt { text, secret: false },
                    Tag::Info => Event::Info(text),
                    Tag::Error => Event::Error(text),
                    Tag::Success => Event::Done(Outcome::Success),
                    Tag::Failure => Event::Done(Outcome::Failure(text)),
                    Tag::Answer | Tag::NoAnswer => continue,
                };
                let done = matches!(event, Event::Done(_));
                if events.unbounded_send(event).is_err() || done {
                    break;
                }
            }
            answer = answers.next() => {
                let Some(answer) = answer else {
                    // The lock dropped the conversation: kill the helper (kill_on_drop).
                    break;
                };
                let mut frame = match &answer {
                    Some(secret) => encode(Tag::Answer, secret.as_bytes()),
                    None => encode(Tag::NoAnswer, &[]),
                };
                drop(answer);
                let sent = stdin.write_all(&frame).await;
                zeroize::Zeroize::zeroize(&mut frame);
                if sent.is_err() {
                    return fail(String::new());
                }
            }
        }
    }
    let _ = child.start_kill();
    let _ = child.wait().await;
}

async fn read_frame(r: &mut (impl AsyncReadExt + Unpin)) -> Option<(Tag, Vec<u8>)> {
    let mut head = [0u8; 5];
    r.read_exact(&mut head).await.ok()?;
    let tag = Tag::from(head[0])?;
    let len = u32::from_le_bytes([head[1], head[2], head[3], head[4]]) as usize;
    if len > MAX_FRAME {
        return None;
    }
    let mut payload = vec![0u8; len];
    r.read_exact(&mut payload).await.ok()?;
    Some((tag, payload))
}

// ── the helper ────────────────────────────────────────────────────────────────────────────

#[repr(C)]
struct PamMessage {
    msg_style: c_int,
    msg: *const c_char,
}

#[repr(C)]
struct PamResponse {
    resp: *mut c_char,
    resp_retcode: c_int,
}

type ConvFn =
    unsafe extern "C" fn(c_int, *mut *const PamMessage, *mut *mut PamResponse, *mut c_void) -> c_int;

#[repr(C)]
struct PamConv {
    conv: Option<ConvFn>,
    appdata_ptr: *mut c_void,
}

#[link(name = "pam")]
unsafe extern "C" {
    fn pam_start(
        service: *const c_char,
        user: *const c_char,
        conv: *const PamConv,
        pamh: *mut *mut c_void,
    ) -> c_int;
    fn pam_start_confdir(
        service: *const c_char,
        user: *const c_char,
        conv: *const PamConv,
        confdir: *const c_char,
        pamh: *mut *mut c_void,
    ) -> c_int;
    fn pam_authenticate(pamh: *mut c_void, flags: c_int) -> c_int;
    fn pam_setcred(pamh: *mut c_void, flags: c_int) -> c_int;
    fn pam_end(pamh: *mut c_void, status: c_int) -> c_int;
    fn pam_strerror(pamh: *mut c_void, errnum: c_int) -> *const c_char;
}

const PAM_SUCCESS: c_int = 0;
const PAM_BUF_ERR: c_int = 5;
const PAM_CONV_ERR: c_int = 19;
const PAM_PROMPT_ECHO_OFF: c_int = 1;
const PAM_PROMPT_ECHO_ON: c_int = 2;
const PAM_ERROR_MSG: c_int = 3;
const PAM_TEXT_INFO: c_int = 4;
const PAM_REFRESH_CRED: c_int = 0x0010;

/// The helper's pipe to the shell.
struct Pipe {
    input: File,
    output: File,
}

impl Pipe {
    /// Move the pipe off fds 0 and 1. A PAM module that prints to stdout would write into the
    /// frames, and one that reads stdin would take the password: they get stderr and
    /// `/dev/null` instead, and nothing a module runs inherits the pipe.
    fn take_stdio() -> std::io::Result<Pipe> {
        fn private(fd: RawFd) -> std::io::Result<File> {
            // SAFETY: fcntl on an fd number; the new fd is ours alone.
            let new = unsafe { libc::fcntl(fd, libc::F_DUPFD_CLOEXEC, 3) };
            if new < 0 {
                return Err(std::io::Error::last_os_error());
            }
            // SAFETY: just made, owned by nothing else.
            Ok(File::from(unsafe { OwnedFd::from_raw_fd(new) }))
        }
        fn point(fd: RawFd, at: RawFd) -> std::io::Result<()> {
            // SAFETY: dup2 on fd numbers.
            if unsafe { libc::dup2(at, fd) } < 0 {
                return Err(std::io::Error::last_os_error());
            }
            Ok(())
        }
        let pipe = Pipe {
            input: private(0)?,
            output: private(1)?,
        };
        let null = File::options().read(true).write(true).open("/dev/null")?;
        point(0, null.as_raw_fd())?;
        // Without a stderr, nowhere: never back into the pipe.
        point(1, 2).or_else(|_| point(1, null.as_raw_fd()))?;
        Ok(pipe)
    }

    fn send(&mut self, tag: Tag, payload: &[u8]) -> bool {
        self.output.write_all(&encode(tag, payload)).is_ok()
    }

    /// The shell's answer: `Some` bytes, or `None` for no answer or a broken pipe.
    fn answer(&mut self) -> Option<Vec<u8>> {
        let mut head = [0u8; 5];
        self.input.read_exact(&mut head).ok()?;
        let len = u32::from_le_bytes([head[1], head[2], head[3], head[4]]) as usize;
        if len > MAX_FRAME {
            return None;
        }
        let mut payload = vec![0u8; len];
        self.input.read_exact(&mut payload).ok()?;
        match Tag::from(head[0]) {
            Some(Tag::Answer) => Some(payload),
            _ => None,
        }
    }
}

/// The conversation function PAM calls: every message goes to the shell, every prompt waits
/// for its answer.
unsafe extern "C" fn conversation(
    n: c_int,
    msgs: *mut *const PamMessage,
    resp: *mut *mut PamResponse,
    data: *mut c_void,
) -> c_int {
    if n <= 0 || msgs.is_null() || resp.is_null() || data.is_null() {
        return PAM_CONV_ERR;
    }
    // SAFETY: `data` is the `Pipe` `run` passed, alive for the whole of pam_authenticate.
    let pipe = unsafe { &mut *(data as *mut Pipe) };
    let n = n as usize;
    // SAFETY: PAM frees this array and each `resp` with free(), so it comes from calloc.
    let replies = unsafe { libc::calloc(n, std::mem::size_of::<PamResponse>()) } as *mut PamResponse;
    if replies.is_null() {
        return PAM_BUF_ERR;
    }
    let mut ok = true;
    for i in 0..n {
        // Linux-PAM passes an array of pointers.
        // SAFETY: PAM gives `n` valid messages.
        let m = unsafe { &**msgs.add(i) };
        let text = if m.msg.is_null() {
            Vec::new()
        } else {
            // SAFETY: a NUL-terminated string from PAM.
            unsafe { CStr::from_ptr(m.msg) }.to_bytes().to_vec()
        };
        let tag = match m.msg_style {
            PAM_PROMPT_ECHO_OFF => Tag::Secret,
            PAM_PROMPT_ECHO_ON => Tag::Visible,
            PAM_ERROR_MSG => Tag::Error,
            PAM_TEXT_INFO => Tag::Info,
            _ => {
                ok = false;
                break;
            }
        };
        if !pipe.send(tag, &text) {
            ok = false;
            break;
        }
        if matches!(tag, Tag::Secret | Tag::Visible) {
            let Some(mut answer) = pipe.answer() else {
                ok = false;
                break;
            };
            // SAFETY: malloc'd, as PAM frees it (after overwriting it, in Linux-PAM).
            let buf = unsafe { libc::calloc(answer.len() + 1, 1) } as *mut u8;
            if !buf.is_null() {
                // SAFETY: `buf` holds answer.len() + 1 bytes, the last one stays NUL.
                unsafe { std::ptr::copy_nonoverlapping(answer.as_ptr(), buf, answer.len()) };
            }
            zeroize::Zeroize::zeroize(&mut answer);
            if buf.is_null() {
                ok = false;
                break;
            }
            // SAFETY: `replies` holds `n` responses.
            unsafe { (*replies.add(i)).resp = buf as *mut c_char };
        }
    }
    if !ok {
        for i in 0..n {
            // SAFETY: each `resp` is null or ours, from calloc.
            unsafe {
                let r = (*replies.add(i)).resp;
                if !r.is_null() {
                    let len = libc::strlen(r);
                    std::ptr::write_bytes(r, 0, len);
                    libc::free(r as *mut c_void);
                }
            }
        }
        // SAFETY: ours, from calloc.
        unsafe { libc::free(replies as *mut c_void) };
        return PAM_CONV_ERR;
    }
    // SAFETY: PAM takes the array.
    unsafe { *resp = replies };
    PAM_SUCCESS
}

/// `hecate-shell pam-helper <service> <user> [<confdir>]`: one PAM conversation over stdin and
/// stdout. Exits 0 when authenticated, 1 when not, 2 on a usage error.
pub fn helper_main(args: &[&str]) -> std::process::ExitCode {
    use std::process::ExitCode;
    // Never in a core dump, never readable through ptrace by the user's other processes.
    // SAFETY: plain prctl.
    unsafe { libc::prctl(libc::PR_SET_DUMPABLE, 0, 0, 0, 0) };
    let (service, user, confdir) = match args {
        [service, user] => (*service, *user, None),
        [service, user, dir] => (*service, *user, Some(*dir)),
        _ => {
            eprintln!("usage: hecate-shell {HELPER_ARG} <service> <user> [<confdir>]");
            return ExitCode::from(2);
        }
    };
    let (Ok(service_c), Ok(user_c)) = (CString::new(service), CString::new(user)) else {
        return ExitCode::from(2);
    };
    let dir_c = match confdir.map(CString::new) {
        Some(Ok(d)) => Some(d),
        Some(Err(_)) => return ExitCode::from(2),
        None => None,
    };
    let mut pipe = match Pipe::take_stdio() {
        Ok(p) => p,
        Err(e) => {
            eprintln!("{HELPER_ARG}: {e}");
            return ExitCode::from(2);
        }
    };
    let conv = PamConv {
        conv: Some(conversation),
        appdata_ptr: &mut pipe as *mut Pipe as *mut c_void,
    };
    let mut handle: *mut c_void = std::ptr::null_mut();
    // SAFETY: valid C strings and a conversation that lives until pam_end.
    let started = unsafe {
        match &dir_c {
            Some(d) => pam_start_confdir(
                service_c.as_ptr(),
                user_c.as_ptr(),
                &conv,
                d.as_ptr(),
                &mut handle,
            ),
            None => pam_start(service_c.as_ptr(), user_c.as_ptr(), &conv, &mut handle),
        }
    };
    if started != PAM_SUCCESS || handle.is_null() {
        let _ = pipe_send(&mut pipe, Tag::Failure, b"PAM did not start");
        return ExitCode::FAILURE;
    }
    // SAFETY: a live handle.
    let status = unsafe { pam_authenticate(handle, 0) };
    if status == PAM_SUCCESS {
        // Refresh credentials (Kerberos tickets and the like); a failure here doesn't keep the
        // screen locked, as in other lockers.
        // SAFETY: a live handle.
        unsafe { pam_setcred(handle, PAM_REFRESH_CRED) };
    }
    let reason = if status == PAM_SUCCESS {
        String::new()
    } else {
        // SAFETY: a live handle; PAM returns a static string.
        let s = unsafe { pam_strerror(handle, status) };
        if s.is_null() {
            String::new()
        } else {
            // SAFETY: NUL-terminated.
            unsafe { CStr::from_ptr(s) }.to_string_lossy().into_owned()
        }
    };
    // SAFETY: ends the handle started above.
    unsafe { pam_end(handle, status) };
    if status == PAM_SUCCESS {
        pipe_send(&mut pipe, Tag::Success, &[]);
        ExitCode::SUCCESS
    } else {
        pipe_send(&mut pipe, Tag::Failure, reason.as_bytes());
        ExitCode::FAILURE
    }
}

fn pipe_send(pipe: &mut Pipe, tag: Tag, payload: &[u8]) -> bool {
    pipe.send(tag, payload)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn frames_round_trip_and_refuse_junk() {
        let mut bytes = encode(Tag::Secret, b"Password: ");
        bytes.extend(encode(Tag::Success, &[]));
        let mut r = &bytes[..];
        assert_eq!(
            read_frame(&mut r).await,
            Some((Tag::Secret, b"Password: ".to_vec()))
        );
        assert_eq!(read_frame(&mut r).await, Some((Tag::Success, vec![])));
        assert_eq!(read_frame(&mut r).await, None, "end of the pipe");
        let mut r = &b"Z\0\0\0\0"[..];
        assert_eq!(read_frame(&mut r).await, None, "an unknown tag");
        let mut huge = vec![b'P'];
        huge.extend(u32::MAX.to_le_bytes());
        assert_eq!(read_frame(&mut &huge[..]).await, None, "too long");
    }

    /// A module that prints, or reads stdin, stays out of the frames.
    #[test]
    fn a_module_that_prints_does_not_reach_the_frames() {
        let (to_child_r, mut to_child_w) = std::io::pipe().unwrap();
        let (mut from_child_r, from_child_w) = std::io::pipe().unwrap();
        // The takeover changes this process's fds 0 and 1, so it runs in a fork.
        // SAFETY: the child touches only its own fds and leaves with _exit.
        let child = unsafe { libc::fork() };
        assert!(child >= 0);
        if child == 0 {
            // SAFETY: as above.
            unsafe {
                libc::dup2(to_child_r.as_raw_fd(), 0);
                libc::dup2(from_child_w.as_raw_fd(), 1);
                libc::close(to_child_w.as_raw_fd());
                libc::close(from_child_w.as_raw_fd());
                let Ok(mut p) = Pipe::take_stdio() else {
                    libc::_exit(3)
                };
                let noise = b"pam_noise: hello\n";
                libc::write(1, noise.as_ptr().cast(), noise.len());
                let mut stolen = [0u8; 16];
                if libc::read(0, stolen.as_mut_ptr().cast(), stolen.len()) != 0 {
                    libc::_exit(4);
                }
                let ok = p.send(Tag::Secret, b"Password: ")
                    && p.answer().as_deref() == Some(&b"hunter2"[..])
                    && p.send(Tag::Success, &[]);
                libc::_exit(if ok { 0 } else { 5 });
            }
        }
        drop((to_child_r, from_child_w));
        to_child_w.write_all(&encode(Tag::Answer, b"hunter2")).unwrap();
        let mut got = Vec::new();
        from_child_r.read_to_end(&mut got).unwrap();
        let mut status = 0;
        // SAFETY: our own child.
        assert_eq!(unsafe { libc::waitpid(child, &mut status, 0) }, child);
        assert_eq!(status, 0, "the child's exit status");
        let mut want = encode(Tag::Secret, b"Password: ");
        want.extend(encode(Tag::Success, &[]));
        assert_eq!(got, want);
    }

    #[test]
    fn prompts_are_cleaned() {
        assert_eq!(super::super::auth::clean_prompt("Password: "), "password");
        assert_eq!(
            super::super::auth::clean_prompt("Verification code:"),
            "verification code"
        );
        assert_eq!(super::super::auth::clean_prompt(""), "password");
    }
}
