//! EGL helpers shared by the subsurface route (Wayland window surface) and the texture routes
//! (surfaceless context rendering into an FBO).

use khronos_egl as egl;
use std::ffi::{CString, c_char, c_void};

pub type Egl = egl::Instance<egl::Static>;

pub const PLATFORM_WAYLAND_KHR: egl::Enum = 0x31D8;
pub const PLATFORM_SURFACELESS_MESA: egl::Enum = 0x31DD;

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
    /// A desktop GL 3.2+ core context (falls back to GLES 3) on `display`.
    pub fn new(platform: egl::Enum, native: *mut c_void, window: bool) -> anyhow::Result<Self> {
        let egl = egl();
        let display = unsafe { egl.get_platform_display(platform, native, &[egl::ATTRIB_NONE]) }?;
        egl.initialize(display)?;
        let surface_type = if window { egl::WINDOW_BIT } else { 0 };
        let try_api = |api: egl::Enum, renderable: egl::Int| -> anyhow::Result<(egl::Config, egl::Context)> {
            egl.bind_api(api)?;
            let attrs = [
                egl::SURFACE_TYPE,
                surface_type,
                egl::RENDERABLE_TYPE,
                renderable,
                egl::RED_SIZE,
                8,
                egl::GREEN_SIZE,
                8,
                egl::BLUE_SIZE,
                8,
                egl::ALPHA_SIZE,
                if window { 0 } else { 8 },
                egl::NONE,
            ];
            let config = egl
                .choose_first_config(display, &attrs)?
                .ok_or_else(|| anyhow::anyhow!("no EGL config"))?;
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
        let (config, context) = try_api(egl::OPENGL_API, egl::OPENGL_BIT)
            .or_else(|_| try_api(egl::OPENGL_ES_API, egl::OPENGL_ES3_BIT))?;
        Ok(Context { egl, display, config, context })
    }

    pub fn make_current(&self, surface: Option<egl::Surface>) -> anyhow::Result<()> {
        self.egl.make_current(self.display, surface, surface, Some(self.context))?;
        Ok(())
    }

    pub fn glow(&self) -> glow::Context {
        unsafe {
            glow::Context::from_loader_function(|name| {
                self.egl
                    .get_proc_address(name)
                    .map(|f| f as *const c_void)
                    .unwrap_or(std::ptr::null())
            })
        }
    }

    pub fn renderer_string(&self, gl: &glow::Context) -> String {
        use glow::HasContext;
        unsafe { format!("{} / {}", gl.get_parameter_string(glow::RENDERER), gl.get_parameter_string(glow::VERSION)) }
    }
}

/// mpv's `get_proc_address` callback.
pub unsafe extern "C" fn get_proc_address(_ctx: *mut c_void, name: *const c_char) -> *mut c_void {
    let name = unsafe { std::ffi::CStr::from_ptr(name) };
    let Ok(name) = name.to_str() else { return std::ptr::null_mut() };
    egl()
        .get_proc_address(name)
        .map(|f| f as *mut c_void)
        .unwrap_or(std::ptr::null_mut())
}

#[allow(dead_code)]
pub fn cstr(s: &str) -> CString {
    CString::new(s).unwrap()
}
