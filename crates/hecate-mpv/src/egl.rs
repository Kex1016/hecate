//! EGL for the subsurface route: a GL 3.2 core context (GLES 3 when that fails) on the
//! window's `wl_display`, a window surface on the video subsurface, and mpv's
//! `get_proc_address`.

use std::ffi::{CStr, c_char, c_void};

use khronos_egl as egl;

pub type Egl = egl::Instance<egl::Static>;

pub const PLATFORM_WAYLAND_KHR: egl::Enum = 0x31D8;

const GL_COLOR_BUFFER_BIT: u32 = 0x4000;
const GL_RENDERER: u32 = 0x1F01;

pub fn egl() -> Egl {
    egl::Instance::new(egl::Static)
}

pub struct Context {
    pub egl: Egl,
    pub display: egl::Display,
    pub config: egl::Config,
    pub context: egl::Context,
}

impl Context {
    /// # Safety
    /// `native_display` must be a live `wl_display` that outlives the context.
    pub unsafe fn new(native_display: *mut c_void) -> Result<Self, crate::Error> {
        let e = |x: egl::Error| crate::Error::Egl(x.to_string());
        let egl = egl();
        let display =
            unsafe { egl.get_platform_display(PLATFORM_WAYLAND_KHR, native_display, &[egl::ATTRIB_NONE]) }
                .map_err(e)?;
        egl.initialize(display).map_err(e)?;
        let attempt =
            |api: egl::Enum, renderable: egl::Int| -> Result<(egl::Config, egl::Context), egl::Error> {
                egl.bind_api(api)?;
                let attrs = [
                    egl::SURFACE_TYPE,
                    egl::WINDOW_BIT,
                    egl::RENDERABLE_TYPE,
                    renderable,
                    egl::RED_SIZE,
                    8,
                    egl::GREEN_SIZE,
                    8,
                    egl::BLUE_SIZE,
                    8,
                    // Opaque: the compositor needn't blend the video.
                    egl::ALPHA_SIZE,
                    0,
                    egl::NONE,
                ];
                let config = egl
                    .choose_first_config(display, &attrs)?
                    .ok_or(egl::Error::BadConfig)?;
                let ctx_attrs = if api == egl::OPENGL_API {
                    vec![
                        egl::CONTEXT_MAJOR_VERSION,
                        3,
                        egl::CONTEXT_MINOR_VERSION,
                        2,
                        egl::CONTEXT_OPENGL_PROFILE_MASK,
                        egl::CONTEXT_OPENGL_CORE_PROFILE_BIT,
                        egl::NONE,
                    ]
                } else {
                    vec![egl::CONTEXT_CLIENT_VERSION, 3, egl::NONE]
                };
                let context = egl.create_context(display, config, None, &ctx_attrs)?;
                Ok((config, context))
            };
        let (config, context) = attempt(egl::OPENGL_API, egl::OPENGL_BIT)
            .or_else(|_| attempt(egl::OPENGL_ES_API, egl::OPENGL_ES3_BIT))
            .map_err(e)?;
        Ok(Context {
            egl,
            display,
            config,
            context,
        })
    }

    pub fn make_current(&self, surface: Option<egl::Surface>) -> Result<(), crate::Error> {
        self.egl
            .make_current(self.display, surface, surface, Some(self.context))
            .map_err(|x| crate::Error::Egl(x.to_string()))
    }

    /// `GL_RENDERER` of the current context.
    pub fn renderer(&self) -> String {
        type GetString = unsafe extern "C" fn(u32) -> *const u8;
        let Some(f) = self.egl.get_proc_address("glGetString") else {
            return String::new();
        };
        let f: GetString = unsafe { std::mem::transmute(f) };
        let p = unsafe { f(GL_RENDERER) };
        if p.is_null() {
            String::new()
        } else {
            unsafe { CStr::from_ptr(p as *const c_char) }
                .to_string_lossy()
                .into_owned()
        }
    }

    /// Clear the current surface to black.
    pub fn clear_black(&self) {
        type ClearColor = unsafe extern "C" fn(f32, f32, f32, f32);
        type Clear = unsafe extern "C" fn(u32);
        if let (Some(cc), Some(c)) = (
            self.egl.get_proc_address("glClearColor"),
            self.egl.get_proc_address("glClear"),
        ) {
            unsafe {
                std::mem::transmute::<extern "system" fn(), ClearColor>(cc)(0.0, 0.0, 0.0, 1.0);
                std::mem::transmute::<extern "system" fn(), Clear>(c)(GL_COLOR_BUFFER_BIT);
            }
        }
    }
}

impl Context {
    /// The bound framebuffer's pixel at (`x`, `y`), for debugging.
    pub fn read_pixel(&self, x: i32, y: i32) -> [u8; 4] {
        type ReadPixels = unsafe extern "C" fn(i32, i32, i32, i32, u32, u32, *mut c_void);
        let mut px = [0u8; 4];
        if let Some(f) = self.egl.get_proc_address("glReadPixels") {
            unsafe {
                std::mem::transmute::<extern "system" fn(), ReadPixels>(f)(
                    x,
                    y,
                    1,
                    1,
                    0x1908, // GL_RGBA
                    0x1401, // GL_UNSIGNED_BYTE
                    px.as_mut_ptr() as *mut c_void,
                );
            }
        }
        px
    }
}

impl Drop for Context {
    fn drop(&mut self) {
        let _ = self.egl.make_current(self.display, None, None, None);
        let _ = self.egl.destroy_context(self.display, self.context);
    }
}

/// Whether a `GL_RENDERER` string is a software rasterizer.
pub fn is_software(renderer: &str) -> bool {
    let r = renderer.to_ascii_lowercase();
    r.contains("llvmpipe") || r.contains("softpipe") || r.contains("swrast") || r.contains("lavapipe")
}

/// mpv's `get_proc_address` callback.
///
/// # Safety
/// `name` must be a NUL-terminated string (mpv passes GL function names).
pub unsafe extern "C" fn get_proc_address(_ctx: *mut c_void, name: *const c_char) -> *mut c_void {
    let name = unsafe { CStr::from_ptr(name) };
    let Ok(name) = name.to_str() else {
        return std::ptr::null_mut();
    };
    egl()
        .get_proc_address(name)
        .map(|f| f as *mut c_void)
        .unwrap_or(std::ptr::null_mut())
}
