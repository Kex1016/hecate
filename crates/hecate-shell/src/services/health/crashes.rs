//! A program of the user's that crashed: systemd-coredump's new file says so. Only its name is
//! said.

use std::collections::{HashMap, VecDeque};
use std::ffi::CString;
use std::os::unix::ffi::OsStrExt;
use std::path::Path;
use std::time::{Duration, Instant};

use notify::event::ModifyKind;
use notify::{EventKind, RecursiveMode, Watcher};

use super::{Notice, Sources, tidy};
use crate::services::privacy::names::Ident;

/// What a core dump's file name tells.
#[derive(Debug, PartialEq)]
pub struct Core {
    pub comm: String,
    pub uid: u32,
}

/// systemd writes `.`, `/`, space and unprintable bytes of the name as `\x2e` and such.
fn unescape(field: &str) -> String {
    let mut out = Vec::with_capacity(field.len());
    let mut rest = field.as_bytes();
    while let Some((&b, after)) = rest.split_first() {
        if b == b'\\'
            && let Some([b'x', code @ ..]) = after.get(..3)
            && let Ok(code) = u8::from_str_radix(&String::from_utf8_lossy(code), 16)
        {
            out.push(code);
            rest = &after[3..];
        } else {
            out.push(b);
            rest = after;
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// `core.<comm>.<uid>.<boot>.<pid>.<time>[.zst]`
pub fn parse(name: &str) -> Option<Core> {
    let mut parts = name.strip_prefix("core.")?.split('.');
    let comm = unescape(parts.next()?);
    let uid = parts.next()?.parse().ok()?;
    let boot = parts.next()?;
    let pid_and_time = parts.next()?.parse::<u64>().is_ok() && parts.next()?.parse::<u64>().is_ok();
    (boot.len() == 32 && pid_and_time).then_some(Core { comm, uid })
}

/// The program as its window would be called: its executable, or what it calls itself when that
/// is a runner such as python.
pub fn name(exe: Option<&str>, comm: &str) -> String {
    tidy(
        &Ident {
            binary: exe.unwrap_or_default().to_owned(),
            name: comm.to_owned(),
            ..Ident::default()
        }
        .app(),
    )
}

const AGAIN: Duration = Duration::from_secs(10 * 60);
const MINUTE: Duration = Duration::from_secs(60);

/// Keeps a program that crashes over and over from filling the screen: each is said once in ten
/// minutes, and three in one minute at most.
#[derive(Default)]
pub struct Limit {
    last: HashMap<String, Instant>,
    recent: VecDeque<Instant>,
}

impl Limit {
    pub fn allow(&mut self, name: &str, now: Instant) -> bool {
        self.last.retain(|_, at| now.duration_since(*at) < AGAIN);
        while self
            .recent
            .front()
            .is_some_and(|at| now.duration_since(*at) >= MINUTE)
        {
            self.recent.pop_front();
        }
        if self.last.contains_key(name) || self.recent.len() >= 3 {
            return false;
        }
        self.last.insert(name.to_owned(), now);
        self.recent.push_back(now);
        true
    }
}

/// One of the attributes systemd-coredump puts on its file.
fn attribute(path: &Path, attribute: &str) -> Option<String> {
    let path = CString::new(path.as_os_str().as_bytes()).ok()?;
    let attribute = CString::new(format!("user.coredump.{attribute}")).ok()?;
    let mut value = [0u8; 4096];
    // SAFETY: both names end in a NUL, and the value goes into a buffer of the length given.
    let length = unsafe {
        libc::getxattr(
            path.as_ptr(),
            attribute.as_ptr(),
            value.as_mut_ptr().cast(),
            value.len(),
        )
    };
    let length = usize::try_from(length).ok()?;
    Some(String::from_utf8_lossy(&value[..length]).into_owned())
}

pub async fn run(sources: &Sources) -> anyhow::Result<()> {
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    // only a file that appears: reading the folder is an event too, and so is every write
    let mut watcher = notify::recommended_watcher(move |event: notify::Result<notify::Event>| {
        if let Ok(event) = event
            && matches!(
                event.kind,
                EventKind::Create(_) | EventKind::Modify(ModifyKind::Name(_))
            )
        {
            for path in event.paths {
                let _ = tx.send(path);
            }
        }
    })?;
    watcher.watch(&sources.coredumps, RecursiveMode::NonRecursive)?;
    let mut limit = Limit::default();
    while let Some(path) = rx.recv().await {
        let Some(core) = path.file_name().and_then(|n| parse(n.to_str()?)) else {
            continue;
        };
        // the name a file was renamed away from comes too
        if core.uid != sources.uid || !path.exists() {
            continue;
        }
        // Ctrl+\ dumps core on purpose
        if attribute(&path, "signal").is_some_and(|s| s == libc::SIGQUIT.to_string()) {
            continue;
        }
        let program = name(attribute(&path, "exe").as_deref(), &core.comm);
        if !limit.allow(&program, Instant::now()) {
            continue;
        }
        let notice = Notice {
            app: "crashes",
            icon: "dialog-error",
            summary: format!("{program} crashed"),
            body: "It stopped unexpectedly. coredumpctl has the details.".into(),
            critical: false,
            actions: &[],
        };
        sources.notifier.send(&notice).await;
    }
    Ok(())
}
