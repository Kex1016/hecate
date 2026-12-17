//! libmpv's client and render API, opened at run time (`dlopen`), so building hecate and
//! running Satchel without a video preview need no mpv. The library is looked up as
//! `$HECATE_LIBMPV`, then the path baked in at build time (`HECATE_LIBMPV` when compiling, set
//! by the Nix package), then `libmpv.so.2` on the loader's path.

#![allow(non_camel_case_types)]

use std::ffi::{c_char, c_double, c_int, c_void};
use std::sync::OnceLock;

pub type mpv_handle = c_void;
pub type mpv_render_context = c_void;

#[repr(C)]
#[derive(Clone, Copy)]
pub struct RenderParam {
    pub ty: c_int,
    pub data: *mut c_void,
}

#[repr(C)]
pub struct OpenglInitParams {
    pub get_proc_address: Option<unsafe extern "C" fn(*mut c_void, *const c_char) -> *mut c_void>,
    pub get_proc_address_ctx: *mut c_void,
}

#[repr(C)]
pub struct OpenglFbo {
    pub fbo: c_int,
    pub w: c_int,
    pub h: c_int,
    pub internal_format: c_int,
}

#[repr(C)]
pub struct Event {
    pub event_id: c_int,
    pub error: c_int,
    pub reply_userdata: u64,
    pub data: *mut c_void,
}

#[repr(C)]
pub struct EventProperty {
    pub name: *const c_char,
    pub format: c_int,
    pub data: *mut c_void,
}

#[repr(C)]
pub struct EventEndFile {
    pub reason: c_int,
    pub error: c_int,
    pub playlist_entry_id: i64,
    pub playlist_insert_id: i64,
    pub playlist_insert_num_entries: c_int,
}

#[repr(C)]
pub struct EventLogMessage {
    pub prefix: *const c_char,
    pub level: *const c_char,
    pub text: *const c_char,
    pub log_level: c_int,
}

pub const PARAM_INVALID: c_int = 0;
pub const PARAM_API_TYPE: c_int = 1;
pub const PARAM_OPENGL_INIT_PARAMS: c_int = 2;
pub const PARAM_OPENGL_FBO: c_int = 3;
pub const PARAM_FLIP_Y: c_int = 4;
pub const PARAM_WL_DISPLAY: c_int = 9;
pub const PARAM_BLOCK_FOR_TARGET_TIME: c_int = 12;
pub const PARAM_SW_SIZE: c_int = 17;
pub const PARAM_SW_FORMAT: c_int = 18;
pub const PARAM_SW_STRIDE: c_int = 19;
pub const PARAM_SW_POINTER: c_int = 20;

pub const UPDATE_FRAME: u64 = 1;

pub const FORMAT_NONE: c_int = 0;
pub const FORMAT_STRING: c_int = 1;
pub const FORMAT_FLAG: c_int = 3;
pub const FORMAT_INT64: c_int = 4;
pub const FORMAT_DOUBLE: c_int = 5;

pub const EVENT_NONE: c_int = 0;
pub const EVENT_SHUTDOWN: c_int = 1;
pub const EVENT_LOG_MESSAGE: c_int = 2;
pub const EVENT_START_FILE: c_int = 6;
pub const EVENT_END_FILE: c_int = 7;
pub const EVENT_FILE_LOADED: c_int = 8;
pub const EVENT_VIDEO_RECONFIG: c_int = 17;
pub const EVENT_SEEK: c_int = 20;
pub const EVENT_PLAYBACK_RESTART: c_int = 21;
pub const EVENT_PROPERTY_CHANGE: c_int = 22;

pub const END_FILE_EOF: c_int = 0;
pub const END_FILE_STOP: c_int = 2;
pub const END_FILE_QUIT: c_int = 3;
pub const END_FILE_ERROR: c_int = 4;

pub const API_OPENGL: &std::ffi::CStr = c"opengl";
pub const API_SW: &std::ffi::CStr = c"sw";
pub const SW_RGB0: &std::ffi::CStr = c"rgb0";

macro_rules! api {
    ($($name:ident: fn($($arg:ty),*) $(-> $ret:ty)?;)*) => {
        /// The functions this crate uses.
        pub struct Api {
            _lib: libloading::Library,
            $(pub $name: unsafe extern "C" fn($($arg),*) $(-> $ret)?,)*
        }

        impl Api {
            fn open(lib: libloading::Library) -> Result<Api, String> {
                unsafe {
                    $(let $name = *lib
                        .get::<unsafe extern "C" fn($($arg),*) $(-> $ret)?>(concat!(stringify!($name), "\0").as_bytes())
                        .map_err(|e| format!("libmpv: {}: {e}", stringify!($name)))?;)*
                    Ok(Api { _lib: lib, $($name,)* })
                }
            }
        }
    };
}

api! {
    mpv_client_api_version: fn() -> u64;
    mpv_create: fn() -> *mut mpv_handle;
    mpv_initialize: fn(*mut mpv_handle) -> c_int;
    mpv_terminate_destroy: fn(*mut mpv_handle);
    mpv_set_option_string: fn(*mut mpv_handle, *const c_char, *const c_char) -> c_int;
    mpv_command: fn(*mut mpv_handle, *mut *const c_char) -> c_int;
    mpv_command_async: fn(*mut mpv_handle, u64, *mut *const c_char) -> c_int;
    mpv_set_property: fn(*mut mpv_handle, *const c_char, c_int, *mut c_void) -> c_int;
    mpv_set_property_string: fn(*mut mpv_handle, *const c_char, *const c_char) -> c_int;
    mpv_get_property: fn(*mut mpv_handle, *const c_char, c_int, *mut c_void) -> c_int;
    mpv_get_property_string: fn(*mut mpv_handle, *const c_char) -> *mut c_char;
    mpv_observe_property: fn(*mut mpv_handle, u64, *const c_char, c_int) -> c_int;
    mpv_request_log_messages: fn(*mut mpv_handle, *const c_char) -> c_int;
    mpv_free: fn(*mut c_void);
    mpv_wait_event: fn(*mut mpv_handle, c_double) -> *mut Event;
    mpv_wakeup: fn(*mut mpv_handle);
    mpv_error_string: fn(c_int) -> *const c_char;
    mpv_render_context_create: fn(*mut *mut mpv_render_context, *mut mpv_handle, *mut RenderParam) -> c_int;
    mpv_render_context_set_update_callback: fn(*mut mpv_render_context, Option<unsafe extern "C" fn(*mut c_void)>, *mut c_void);
    mpv_render_context_update: fn(*mut mpv_render_context) -> u64;
    mpv_render_context_render: fn(*mut mpv_render_context, *mut RenderParam) -> c_int;
    mpv_render_context_report_swap: fn(*mut mpv_render_context);
    mpv_render_context_free: fn(*mut mpv_render_context);
}

/// Candidates in order.
fn candidates() -> Vec<std::ffi::OsString> {
    let mut out = Vec::new();
    if let Some(p) = std::env::var_os("HECATE_LIBMPV").filter(|p| !p.is_empty()) {
        out.push(p);
    }
    if let Some(p) = option_env!("HECATE_LIBMPV").filter(|p| !p.is_empty()) {
        out.push(p.into());
    }
    out.push("libmpv.so.2".into());
    out.push("libmpv.so".into());
    out
}

/// libmpv, opened once. The error says what was tried.
pub fn api() -> Result<&'static Api, crate::Error> {
    static API: OnceLock<Result<Api, String>> = OnceLock::new();
    API.get_or_init(|| {
        let mut errors = Vec::new();
        for c in candidates() {
            match unsafe { libloading::Library::new(&c) } {
                Ok(lib) => {
                    let api = Api::open(lib)?;
                    // The client API's major version is in the high 16 bits; 2.x is mpv 0.35+.
                    let v = unsafe { (api.mpv_client_api_version)() };
                    if v >> 16 < 2 {
                        return Err(format!(
                            "libmpv client API {}.{} is too old (need 2.x)",
                            v >> 16,
                            v & 0xffff
                        ));
                    }
                    return Ok(api);
                }
                Err(e) => errors.push(format!("{}: {e}", c.to_string_lossy())),
            }
        }
        Err(format!("libmpv not found ({})", errors.join("; ")))
    })
    .as_ref()
    .map_err(|e| crate::Error::NoLibmpv(e.clone()))
}

pub fn param(ty: c_int, data: *mut c_void) -> RenderParam {
    RenderParam { ty, data }
}

pub fn end() -> RenderParam {
    RenderParam {
        ty: PARAM_INVALID,
        data: std::ptr::null_mut(),
    }
}
