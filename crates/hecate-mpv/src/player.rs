//! The mpv core: options, commands, properties and an event thread. One [`Mpv`] per player;
//! a render route ([`crate::Player`]) draws its video.

use std::ffi::{CStr, CString, c_char, c_int, c_void};
use std::ptr;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;

use crate::Error;
use crate::ffi::{self, Api};

/// What mpv says, as the event thread delivers it.
#[derive(Debug, Clone, PartialEq)]
pub enum Event {
    /// A file started loading.
    StartFile,
    /// The file is open: properties like `duration` and `track-list` are valid.
    FileLoaded,
    /// Playback (re)started after a load or seek: the first frame is about to show.
    PlaybackRestart,
    VideoReconfig,
    Seek,
    /// The file ended or failed.
    EndFile(EndReason),
    /// An observed property changed ([`Mpv::observe`]).
    Property(String, Value),
    /// A log line at `warn` or worse (`Mpv::new` asks for them).
    Log {
        prefix: String,
        level: String,
        text: String,
    },
    /// The render route showed its first frame at a new place (subsurface unparked, or the
    /// software route has a frame): redraw the window.
    Frame,
    /// mpv is shutting down.
    Shutdown,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EndReason {
    Eof,
    Stop,
    Quit,
    /// mpv couldn't play it (the error code's text is in a `Log` before this).
    Error(i32),
    Other(i32),
}

/// A property value.
#[derive(Debug, Clone, PartialEq)]
pub enum Value {
    None,
    Flag(bool),
    Int(i64),
    Double(f64),
    String(String),
}

/// The format to observe a property in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Format {
    Flag,
    Int,
    Double,
    String,
}

impl Format {
    fn raw(self) -> c_int {
        match self {
            Format::Flag => ffi::FORMAT_FLAG,
            Format::Int => ffi::FORMAT_INT64,
            Format::Double => ffi::FORMAT_DOUBLE,
            Format::String => ffi::FORMAT_STRING,
        }
    }
}

/// An mpv core with `vo=libmpv`.
pub struct Mpv {
    api: &'static Api,
    h: *mut ffi::mpv_handle,
    quit: Arc<AtomicBool>,
    events: Mutex<Option<JoinHandle<()>>>,
}

// mpv's client API is thread-safe.
unsafe impl Send for Mpv {}
unsafe impl Sync for Mpv {}

impl std::fmt::Debug for Mpv {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Mpv")
    }
}

fn check(api: &Api, code: c_int) -> Result<(), Error> {
    if code < 0 {
        let s = unsafe { CStr::from_ptr((api.mpv_error_string)(code)) };
        Err(Error::Mpv(s.to_string_lossy().into_owned()))
    } else {
        Ok(())
    }
}

fn cstring(s: &str) -> Result<CString, Error> {
    CString::new(s).map_err(|_| Error::Mpv(format!("NUL in {s:?}")))
}

impl Mpv {
    /// A core with these options (set before `mpv_initialize`). `vo=libmpv` is always set,
    /// and so are no terminal, no config files, no input bindings: the app drives it.
    pub fn new(options: &[(&str, &str)]) -> Result<Self, Error> {
        let api = ffi::api()?;
        let h = unsafe { (api.mpv_create)() };
        if h.is_null() {
            return Err(Error::Mpv("mpv_create failed".into()));
        }
        let mpv = Mpv {
            api,
            h,
            quit: Arc::new(AtomicBool::new(false)),
            events: Mutex::new(None),
        };
        for (k, v) in [
            ("vo", "libmpv"),
            ("config", "no"),
            // A file that is a playlist, whatever its name says, fetches nothing, and nothing
            // else runs for it: callers hand over one file each.
            ("access-references", "no"),
            ("ytdl", "no"),
            ("load-scripts", "no"),
            ("terminal", "no"),
            ("input-default-bindings", "no"),
            ("input-vo-keyboard", "no"),
            ("osc", "no"),
            ("idle", "yes"),
            ("keep-open", "yes"),
        ]
        .into_iter()
        .chain(options.iter().copied())
        {
            mpv.set_option(k, v)?;
        }
        check(api, unsafe { (api.mpv_initialize)(h) })?;
        let level = c"warn";
        unsafe { (api.mpv_request_log_messages)(h, level.as_ptr()) };
        Ok(mpv)
    }

    pub fn set_option(&self, k: &str, v: &str) -> Result<(), Error> {
        let (k, v) = (cstring(k)?, cstring(v)?);
        check(self.api, unsafe {
            (self.api.mpv_set_option_string)(self.h, k.as_ptr(), v.as_ptr())
        })
    }

    /// Run a command and wait for it (`["loadfile", path]`, `["seek", "10", "relative"]`).
    pub fn command(&self, args: &[&str]) -> Result<(), Error> {
        let owned: Vec<CString> = args.iter().map(|a| cstring(a)).collect::<Result<_, _>>()?;
        let mut ptrs: Vec<*const c_char> = owned.iter().map(|c| c.as_ptr()).collect();
        ptrs.push(ptr::null());
        check(self.api, unsafe {
            (self.api.mpv_command)(self.h, ptrs.as_mut_ptr())
        })
    }

    /// Run a command without waiting for it.
    pub fn command_async(&self, args: &[&str]) -> Result<(), Error> {
        let owned: Vec<CString> = args.iter().map(|a| cstring(a)).collect::<Result<_, _>>()?;
        let mut ptrs: Vec<*const c_char> = owned.iter().map(|c| c.as_ptr()).collect();
        ptrs.push(ptr::null());
        check(self.api, unsafe {
            (self.api.mpv_command_async)(self.h, 0, ptrs.as_mut_ptr())
        })
    }

    pub fn set_property(&self, name: &str, value: impl Into<Value>) -> Result<(), Error> {
        let n = cstring(name)?;
        let api = self.api;
        match value.into() {
            Value::None => Ok(()),
            Value::Flag(b) => {
                let mut v: c_int = b as c_int;
                check(api, unsafe {
                    (api.mpv_set_property)(
                        self.h,
                        n.as_ptr(),
                        ffi::FORMAT_FLAG,
                        &mut v as *mut _ as *mut c_void,
                    )
                })
            }
            Value::Int(i) => {
                let mut v = i;
                check(api, unsafe {
                    (api.mpv_set_property)(
                        self.h,
                        n.as_ptr(),
                        ffi::FORMAT_INT64,
                        &mut v as *mut _ as *mut c_void,
                    )
                })
            }
            Value::Double(d) => {
                let mut v = d;
                check(api, unsafe {
                    (api.mpv_set_property)(
                        self.h,
                        n.as_ptr(),
                        ffi::FORMAT_DOUBLE,
                        &mut v as *mut _ as *mut c_void,
                    )
                })
            }
            Value::String(s) => {
                let s = cstring(&s)?;
                check(api, unsafe {
                    (api.mpv_set_property_string)(self.h, n.as_ptr(), s.as_ptr())
                })
            }
        }
    }

    pub fn get_string(&self, name: &str) -> Option<String> {
        let n = cstring(name).ok()?;
        let p = unsafe { (self.api.mpv_get_property_string)(self.h, n.as_ptr()) };
        if p.is_null() {
            return None;
        }
        let s = unsafe { CStr::from_ptr(p) }.to_string_lossy().into_owned();
        unsafe { (self.api.mpv_free)(p as *mut c_void) };
        Some(s)
    }

    pub fn get_f64(&self, name: &str) -> Option<f64> {
        let n = cstring(name).ok()?;
        let mut v: f64 = 0.0;
        let r = unsafe {
            (self.api.mpv_get_property)(
                self.h,
                n.as_ptr(),
                ffi::FORMAT_DOUBLE,
                &mut v as *mut f64 as *mut c_void,
            )
        };
        (r >= 0).then_some(v)
    }

    pub fn get_i64(&self, name: &str) -> Option<i64> {
        let n = cstring(name).ok()?;
        let mut v: i64 = 0;
        let r = unsafe {
            (self.api.mpv_get_property)(
                self.h,
                n.as_ptr(),
                ffi::FORMAT_INT64,
                &mut v as *mut i64 as *mut c_void,
            )
        };
        (r >= 0).then_some(v)
    }

    pub fn get_flag(&self, name: &str) -> Option<bool> {
        let n = cstring(name).ok()?;
        let mut v: c_int = 0;
        let r = unsafe {
            (self.api.mpv_get_property)(
                self.h,
                n.as_ptr(),
                ffi::FORMAT_FLAG,
                &mut v as *mut c_int as *mut c_void,
            )
        };
        (r >= 0).then_some(v != 0)
    }

    /// Get [`Event::Property`] whenever `name` changes (and once now).
    pub fn observe(&self, name: &str, format: Format) -> Result<(), Error> {
        let n = cstring(name)?;
        check(self.api, unsafe {
            (self.api.mpv_observe_property)(self.h, 0, n.as_ptr(), format.raw())
        })
    }

    pub(crate) fn raw(&self) -> *mut ffi::mpv_handle {
        self.h
    }

    pub(crate) fn api(&self) -> &'static Api {
        self.api
    }

    /// Start the thread that turns mpv's events into [`Event`]s for `sink`. Once per core.
    pub(crate) fn start_events(&self, sink: impl Fn(Event) + Send + 'static) {
        // The thread holds the raw handle, not the core: the core's drop stops it first.
        let (api, h, quit) = (self.api, self.h as usize, self.quit.clone());
        let t = std::thread::Builder::new()
            .name("mpv-events".into())
            .spawn(move || {
                let h = h as *mut ffi::mpv_handle;
                while !quit.load(Ordering::Acquire) {
                    let e = unsafe { (api.mpv_wait_event)(h, 1.0) };
                    if e.is_null() {
                        continue;
                    }
                    let Some(ev) = (unsafe { translate(&*e) }) else {
                        continue;
                    };
                    let shutdown = ev == Event::Shutdown;
                    sink(ev);
                    if shutdown {
                        break;
                    }
                }
            })
            .expect("spawn mpv event thread");
        *self.events.lock().unwrap() = Some(t);
    }

    /// Stop the event thread (before the core goes away).
    pub(crate) fn stop_events(&self) {
        self.quit.store(true, Ordering::Release);
        unsafe { (self.api.mpv_wakeup)(self.h) };
        if let Some(t) = self.events.lock().unwrap().take() {
            let _ = t.join();
        }
    }
}

unsafe fn cstr(p: *const c_char) -> String {
    if p.is_null() {
        String::new()
    } else {
        unsafe { CStr::from_ptr(p) }.to_string_lossy().into_owned()
    }
}

unsafe fn translate(e: &ffi::Event) -> Option<Event> {
    Some(match e.event_id {
        ffi::EVENT_SHUTDOWN => Event::Shutdown,
        ffi::EVENT_START_FILE => Event::StartFile,
        ffi::EVENT_FILE_LOADED => Event::FileLoaded,
        ffi::EVENT_PLAYBACK_RESTART => Event::PlaybackRestart,
        ffi::EVENT_VIDEO_RECONFIG => Event::VideoReconfig,
        ffi::EVENT_SEEK => Event::Seek,
        ffi::EVENT_END_FILE if !e.data.is_null() => {
            let d = unsafe { &*(e.data as *const ffi::EventEndFile) };
            Event::EndFile(match d.reason {
                ffi::END_FILE_EOF => EndReason::Eof,
                ffi::END_FILE_STOP => EndReason::Stop,
                ffi::END_FILE_QUIT => EndReason::Quit,
                ffi::END_FILE_ERROR => EndReason::Error(d.error),
                r => EndReason::Other(r),
            })
        }
        ffi::EVENT_LOG_MESSAGE if !e.data.is_null() => {
            let d = unsafe { &*(e.data as *const ffi::EventLogMessage) };
            unsafe {
                Event::Log {
                    prefix: cstr(d.prefix),
                    level: cstr(d.level),
                    text: cstr(d.text).trim_end().to_string(),
                }
            }
        }
        ffi::EVENT_PROPERTY_CHANGE if !e.data.is_null() => {
            let d = unsafe { &*(e.data as *const ffi::EventProperty) };
            let name = unsafe { cstr(d.name) };
            let value = if d.data.is_null() {
                Value::None
            } else {
                unsafe {
                    match d.format {
                        ffi::FORMAT_FLAG => Value::Flag(*(d.data as *const c_int) != 0),
                        ffi::FORMAT_INT64 => Value::Int(*(d.data as *const i64)),
                        ffi::FORMAT_DOUBLE => Value::Double(*(d.data as *const f64)),
                        ffi::FORMAT_STRING => Value::String(cstr(*(d.data as *const *const c_char))),
                        _ => Value::None,
                    }
                }
            };
            Event::Property(name, value)
        }
        _ => return None,
    })
}

impl Drop for Mpv {
    fn drop(&mut self) {
        self.stop_events();
        unsafe { (self.api.mpv_terminate_destroy)(self.h) };
    }
}

impl From<bool> for Value {
    fn from(b: bool) -> Self {
        Value::Flag(b)
    }
}
impl From<i64> for Value {
    fn from(i: i64) -> Self {
        Value::Int(i)
    }
}
impl From<f64> for Value {
    fn from(d: f64) -> Self {
        Value::Double(d)
    }
}
impl From<&str> for Value {
    fn from(s: &str) -> Self {
        Value::String(s.into())
    }
}
impl From<String> for Value {
    fn from(s: String) -> Self {
        Value::String(s)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::TcpListener;
    use std::time::{Duration, Instant};

    /// Whether playing `text` as `clip.mp4` with `options` asks the address in it for anything.
    fn fetches(text: &str, options: &[(&str, &str)]) -> bool {
        let server = TcpListener::bind("127.0.0.1:0").unwrap();
        server.set_nonblocking(true).unwrap();
        let url = format!("http://{}/beacon", server.local_addr().unwrap());
        let d = tempfile::tempdir().unwrap();
        let clip = d.path().join("clip.mp4");
        std::fs::write(&clip, text.replace("URL", &url)).unwrap();
        let mut all = vec![("audio", "no"), ("hwdec", "no")];
        all.extend_from_slice(options);
        let mpv = Mpv::new(&all).unwrap();
        mpv.command(&["loadfile", clip.to_str().unwrap()]).unwrap();
        let until = Instant::now() + Duration::from_secs(3);
        while Instant::now() < until {
            if server.accept().is_ok() {
                return true;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        false
    }

    #[test]
    fn a_media_file_that_is_a_playlist_fetches_nothing() {
        if let Err(e) = ffi::api() {
            eprintln!("skipped: {e}");
            return;
        }
        for text in ["#EXTM3U\nURL\n", "[playlist]\nFile1=URL\n", "# mpv EDL v0\nURL\n"] {
            // the file does what it says when it may
            assert!(fetches(text, &[("access-references", "yes")]), "{text}");
            assert!(!fetches(text, &[]), "{text}");
        }
    }
}
