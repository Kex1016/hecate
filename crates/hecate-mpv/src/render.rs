//! mpv's render context (`mpv_render_context`), for both routes.

use std::ffi::c_void;
use std::ptr;

use crate::Error;
use crate::ffi::{self, Api, RenderParam};
use crate::player::Mpv;

/// Must be dropped before its [`Mpv`], on the thread (and GL context) that made it.
pub struct RenderContext {
    api: &'static Api,
    ctx: *mut ffi::mpv_render_context,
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
    /// `params` must be valid for the call (and the GL context current, for GL).
    pub unsafe fn new(mpv: &Mpv, params: &mut [RenderParam]) -> Result<Self, Error> {
        let api = mpv.api();
        let mut ctx = ptr::null_mut();
        let r = unsafe { (api.mpv_render_context_create)(&mut ctx, mpv.raw(), params.as_mut_ptr()) };
        if r < 0 {
            return Err(Error::Mpv(format!("render context: error {r}")));
        }
        Ok(RenderContext { api, ctx, _cb: None })
    }

    /// `f` runs on an mpv thread whenever [`Self::update`] should be called. It must not call
    /// into mpv.
    pub fn set_update_callback(&mut self, f: impl Fn() + Send + Sync + 'static) {
        let b: Box<Box<dyn Fn() + Send + Sync>> = Box::new(Box::new(f));
        let p = &*b as *const Box<dyn Fn() + Send + Sync> as *mut c_void;
        unsafe { (self.api.mpv_render_context_set_update_callback)(self.ctx, Some(update_trampoline), p) };
        self._cb = Some(b);
    }

    pub fn update(&self) -> u64 {
        unsafe { (self.api.mpv_render_context_update)(self.ctx) }
    }

    /// # Safety
    /// The params must be valid for the call; for GL the context must be current.
    pub unsafe fn render(&self, params: &mut [RenderParam]) -> Result<(), Error> {
        let r = unsafe { (self.api.mpv_render_context_render)(self.ctx, params.as_mut_ptr()) };
        if r < 0 {
            Err(Error::Mpv(format!("render: error {r}")))
        } else {
            Ok(())
        }
    }

    pub fn report_swap(&self) {
        unsafe { (self.api.mpv_render_context_report_swap)(self.ctx) };
    }
}

impl Drop for RenderContext {
    fn drop(&mut self) {
        unsafe {
            (self.api.mpv_render_context_set_update_callback)(self.ctx, None, ptr::null_mut());
            (self.api.mpv_render_context_free)(self.ctx);
        }
    }
}
