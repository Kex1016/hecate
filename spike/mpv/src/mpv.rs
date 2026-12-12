//! A small hand-written libmpv binding: the client API and the render API (OpenGL and software).

use std::ffi::{CStr, CString, c_char, c_double, c_int, c_void};
use std::ptr;

#[allow(non_camel_case_types)]
type mpv_handle = c_void;
#[allow(non_camel_case_types)]
type mpv_render_context = c_void;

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
struct MpvEvent {
    event_id: c_int,
    error: c_int,
    reply_userdata: u64,
    data: *mut c_void,
}

pub const PARAM_INVALID: c_int = 0;
pub const PARAM_API_TYPE: c_int = 1;
pub const PARAM_OPENGL_INIT_PARAMS: c_int = 2;
pub const PARAM_OPENGL_FBO: c_int = 3;
pub const PARAM_FLIP_Y: c_int = 4;
pub const PARAM_WL_DISPLAY: c_int = 9;
pub const PARAM_ADVANCED_CONTROL: c_int = 10;
pub const PARAM_BLOCK_FOR_TARGET_TIME: c_int = 12;
pub const PARAM_SW_SIZE: c_int = 17;
pub const PARAM_SW_FORMAT: c_int = 18;
pub const PARAM_SW_STRIDE: c_int = 19;
pub const PARAM_SW_POINTER: c_int = 20;

pub const UPDATE_FRAME: u64 = 1;

const FORMAT_DOUBLE: c_int = 5;
const FORMAT_INT64: c_int = 4;

pub const EVENT_SHUTDOWN: c_int = 1;
pub const EVENT_FILE_LOADED: c_int = 8;
pub const EVENT_END_FILE: c_int = 7;
pub const EVENT_PLAYBACK_RESTART: c_int = 21;

#[link(name = "mpv")]
unsafe extern "C" {
    fn mpv_create() -> *mut mpv_handle;
    fn mpv_initialize(ctx: *mut mpv_handle) -> c_int;
    fn mpv_terminate_destroy(ctx: *mut mpv_handle);
    fn mpv_set_option_string(ctx: *mut mpv_handle, name: *const c_char, data: *const c_char) -> c_int;
    fn mpv_command(ctx: *mut mpv_handle, args: *mut *const c_char) -> c_int;
    fn mpv_get_property(ctx: *mut mpv_handle, name: *const c_char, format: c_int, data: *mut c_void) -> c_int;
    fn mpv_get_property_string(ctx: *mut mpv_handle, name: *const c_char) -> *mut c_char;
    fn mpv_free(data: *mut c_void);
    fn mpv_wait_event(ctx: *mut mpv_handle, timeout: c_double) -> *mut MpvEvent;
    fn mpv_error_string(error: c_int) -> *const c_char;

    fn mpv_render_context_create(res: *mut *mut mpv_render_context, mpv: *mut mpv_handle, params: *mut RenderParam) -> c_int;
    fn mpv_render_context_set_update_callback(
        ctx: *mut mpv_render_context,
        callback: Option<unsafe extern "C" fn(*mut c_void)>,
        callback_ctx: *mut c_void,
    );
    fn mpv_render_context_update(ctx: *mut mpv_render_context) -> u64;
    fn mpv_render_context_render(ctx: *mut mpv_render_context, params: *mut RenderParam) -> c_int;
    fn mpv_render_context_report_swap(ctx: *mut mpv_render_context);
    fn mpv_render_context_free(ctx: *mut mpv_render_context);
}

fn err(code: c_int) -> anyhow::Error {
    let s = unsafe { CStr::from_ptr(mpv_error_string(code)) };
    anyhow::anyhow!("mpv: {}", s.to_string_lossy())
}

fn check(code: c_int) -> anyhow::Result<()> {
    if code < 0 { Err(err(code)) } else { Ok(()) }
}

/// The mpv core. Lives as long as the render context that uses it.
pub struct Mpv {
    h: *mut mpv_handle,
}

unsafe impl Send for Mpv {}
unsafe impl Sync for Mpv {}

impl Mpv {
    /// `options` are mpv options (`vo=libmpv` is always set).
    pub fn new(options: &[(&str, &str)]) -> anyhow::Result<Self> {
        let h = unsafe { mpv_create() };
        anyhow::ensure!(!h.is_null(), "mpv_create failed");
        let mpv = Mpv { h };
        mpv.set_option("vo", "libmpv")?;
        for (k, v) in options {
            mpv.set_option(k, v)?;
        }
        check(unsafe { mpv_initialize(h) })?;
        Ok(mpv)
    }

    pub fn set_option(&self, k: &str, v: &str) -> anyhow::Result<()> {
        let k = CString::new(k)?;
        let v = CString::new(v)?;
        check(unsafe { mpv_set_option_string(self.h, k.as_ptr(), v.as_ptr()) })
    }

    pub fn command(&self, args: &[&str]) -> anyhow::Result<()> {
        let owned: Vec<CString> = args.iter().map(|a| CString::new(*a).unwrap()).collect();
        let mut ptrs: Vec<*const c_char> = owned.iter().map(|c| c.as_ptr()).collect();
        ptrs.push(ptr::null());
        check(unsafe { mpv_command(self.h, ptrs.as_mut_ptr()) })
    }

    pub fn get_f64(&self, name: &str) -> Option<f64> {
        let n = CString::new(name).ok()?;
        let mut v: f64 = 0.0;
        let r = unsafe { mpv_get_property(self.h, n.as_ptr(), FORMAT_DOUBLE, &mut v as *mut f64 as *mut c_void) };
        (r >= 0).then_some(v)
    }

    pub fn get_i64(&self, name: &str) -> Option<i64> {
        let n = CString::new(name).ok()?;
        let mut v: i64 = 0;
        let r = unsafe { mpv_get_property(self.h, n.as_ptr(), FORMAT_INT64, &mut v as *mut i64 as *mut c_void) };
        (r >= 0).then_some(v)
    }

    pub fn get_string(&self, name: &str) -> Option<String> {
        let n = CString::new(name).ok()?;
        let p = unsafe { mpv_get_property_string(self.h, n.as_ptr()) };
        if p.is_null() {
            return None;
        }
        let s = unsafe { CStr::from_ptr(p) }.to_string_lossy().into_owned();
        unsafe { mpv_free(p as *mut c_void) };
        Some(s)
    }

    /// Waits for the next event; returns its id (0 = none within `timeout`).
    pub fn wait_event(&self, timeout: f64) -> c_int {
        let e = unsafe { mpv_wait_event(self.h, timeout) };
        if e.is_null() { 0 } else { unsafe { (*e).event_id } }
    }

    pub fn raw(&self) -> *mut c_void {
        self.h
    }
}

impl Drop for Mpv {
    fn drop(&mut self) {
        unsafe { mpv_terminate_destroy(self.h) };
    }
}

/// A render context. Must be dropped before its [`Mpv`], on the thread (and GL context) that
/// created it.
pub struct RenderContext {
    ctx: *mut mpv_render_context,
    // Keeps the boxed callback alive.
    _cb: Option<Box<Box<dyn Fn() + Send + Sync>>>,
}

unsafe impl Send for RenderContext {}

unsafe extern "C" fn update_trampoline(data: *mut c_void) {
    let f = unsafe { &*(data as *const Box<dyn Fn() + Send + Sync>) };
    f();
}

impl RenderContext {
    /// # Safety
    /// `params` must be valid for the duration of the call (and the GL context current, for GL).
    pub unsafe fn new(mpv: &Mpv, params: &mut [RenderParam]) -> anyhow::Result<Self> {
        let mut ctx = ptr::null_mut();
        check(unsafe { mpv_render_context_create(&mut ctx, mpv.h, params.as_mut_ptr()) })?;
        Ok(RenderContext { ctx, _cb: None })
    }

    /// `f` runs on an mpv thread whenever [`Self::update`] should be called. It must not call
    /// into mpv.
    pub fn set_update_callback(&mut self, f: impl Fn() + Send + Sync + 'static) {
        let b: Box<Box<dyn Fn() + Send + Sync>> = Box::new(Box::new(f));
        let p = &*b as *const Box<dyn Fn() + Send + Sync> as *mut c_void;
        unsafe { mpv_render_context_set_update_callback(self.ctx, Some(update_trampoline), p) };
        self._cb = Some(b);
    }

    pub fn update(&self) -> u64 {
        unsafe { mpv_render_context_update(self.ctx) }
    }

    /// # Safety
    /// The params must be valid for the call; for GL the context must be current.
    pub unsafe fn render(&self, params: &mut [RenderParam]) -> anyhow::Result<()> {
        check(unsafe { mpv_render_context_render(self.ctx, params.as_mut_ptr()) })
    }

    pub fn report_swap(&self) {
        unsafe { mpv_render_context_report_swap(self.ctx) };
    }
}

impl Drop for RenderContext {
    fn drop(&mut self) {
        unsafe {
            mpv_render_context_set_update_callback(self.ctx, None, ptr::null_mut());
            mpv_render_context_free(self.ctx);
        }
    }
}

pub fn param(ty: c_int, data: *mut c_void) -> RenderParam {
    RenderParam { ty, data }
}

pub fn end() -> RenderParam {
    RenderParam { ty: PARAM_INVALID, data: ptr::null_mut() }
}

pub const API_OPENGL: &CStr = c"opengl";
pub const API_SW: &CStr = c"sw";
pub const SW_RGB0: &CStr = c"rgb0";
