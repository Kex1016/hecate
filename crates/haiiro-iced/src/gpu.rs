//! Draw with Vulkan alone where it works.
//!
//! iced sets up every graphics library wgpu knows before it picks a card, and keeps them all: with
//! Vulkan picked, a whole OpenGL driver stays loaded (about 28 MB in each program) and never draws
//! anything. wgpu can be told which libraries to look at, in `$WGPU_BACKEND`, so
//! [`prefer_vulkan`] tries Vulkan first, as far as iced would go: the card, a surface on it, the
//! device. Only when all of that works on a real graphics card is OpenGL left out. In every other
//! case nothing changes: a virtual machine draws with OpenGL, and a machine without either in
//! software.
//!
//! The variable is only for iced to read, once, when it opens the first surface. [`drawing`] takes
//! it out again there: a program started from this one makes its own choice.

use std::panic::{AssertUnwindSafe, catch_unwind};
use std::ptr::NonNull;
use std::sync::atomic::{AtomicBool, Ordering};

use iced::futures::FutureExt;
use iced::wgpu::{self, rwh};
use wayland_client::globals::{GlobalListContents, registry_queue_init};
use wayland_client::protocol::{wl_compositor::WlCompositor, wl_registry::WlRegistry, wl_surface::WlSurface};
use wayland_client::{Connection, Dispatch, Proxy, QueueHandle, delegate_noop};

/// The variable wgpu's choice is read from.
const BACKEND: &str = "WGPU_BACKEND";

/// `$WGPU_BACKEND` is in the environment, and this program put it there.
static OURS: AtomicBool = AtomicBool::new(false);

/// Leave OpenGL out for this program when Vulkan works. Call it at the start of `main`, before
/// there are other threads and before iced runs. A `$WGPU_BACKEND` that is set stands, and
/// `$ICED_BACKEND` too when it asks for software drawing. Every surface's view calls [`drawing`].
pub fn prefer_vulkan() {
    if !undecided(|name| std::env::var(name).ok()) {
        return;
    }
    let tried = catch_unwind(AssertUnwindSafe(try_vulkan)).unwrap_or_else(|_| Err("it panicked".into()));
    match tried {
        Ok(card) => {
            log::debug!("haiiro-iced: drawing with Vulkan on {card}");
            choose();
        }
        Err(why) => log::debug!("haiiro-iced: not choosing Vulkan by itself: {why}"),
    }
}

fn choose() {
    // SAFETY: called before the program starts threads, and the driver's own ended with the
    // device in `try_vulkan`.
    unsafe { std::env::set_var(BACKEND, "vulkan") };
    OURS.store(true, Ordering::Release);
}

/// iced has its graphics card: it asks for the first view of a surface only then. From here on,
/// what this program starts gets the environment as it was. Costs nothing when called again.
pub fn drawing() {
    if OURS.load(Ordering::Relaxed) && OURS.swap(false, Ordering::AcqRel) {
        // SAFETY: Rust's own readers of the environment share a lock with this, `Command`
        // included. C code (the graphics driver, PipeWire) reads it with `getenv`, which glibc
        // makes safe against a removal in another thread since 2.41, and the variable's memory is never freed.
        unsafe { std::env::remove_var(BACKEND) };
    }
}

/// Whether nobody chose how to draw yet. A connection handed over in `$WAYLAND_SOCKET` works
/// once, so a trial would take it from iced.
fn undecided(var: impl Fn(&str) -> Option<String>) -> bool {
    var(BACKEND).is_none()
        && var("WAYLAND_SOCKET").is_none()
        && var("ICED_BACKEND").is_none_or(|b| b.split(',').any(|b| b.trim() == "wgpu"))
}

/// Whether leaving OpenGL out can't change which card draws. A software Vulkan (`llvmpipe`) comes
/// after an OpenGL card in wgpu's order, so OpenGL has to stay in view beside it.
fn real(kind: wgpu::DeviceType) -> bool {
    matches!(
        kind,
        wgpu::DeviceType::DiscreteGpu | wgpu::DeviceType::IntegratedGpu
    )
}

/// The card's name, once Vulkan has made a device on it that can draw on this compositor.
fn try_vulkan() -> Result<String, String> {
    let instance = wgpu::Instance::new(&wgpu::InstanceDescriptor {
        backends: wgpu::Backends::VULKAN,
        flags: wgpu::InstanceFlags::empty(),
        ..Default::default()
    });
    // Asked before anything else: without a real card there is nothing to try.
    if !instance
        .enumerate_adapters(wgpu::Backends::VULKAN)
        .iter()
        .any(|a| real(a.get_info().device_type))
    {
        return Err("no Vulkan graphics card".into());
    }

    let window = Window::new()?;
    // SAFETY: `window` lives until the end of this function, and `surface` is dropped before it.
    let surface = unsafe { instance.create_surface_unsafe(window.target()?) }.map_err(|e| e.to_string())?;
    // As iced asks for it.
    let adapter = now(instance.request_adapter(&wgpu::RequestAdapterOptions {
        power_preference: wgpu::PowerPreference::from_env().unwrap_or(wgpu::PowerPreference::HighPerformance),
        compatible_surface: Some(&surface),
        force_fallback_adapter: false,
    }))?;
    let info = adapter.get_info();
    if !real(info.device_type) {
        return Err(format!("only {} can draw here", info.name));
    }
    if surface.get_capabilities(&adapter).formats.is_empty() {
        return Err(format!("{} can't draw on this compositor", info.name));
    }
    now(adapter.request_device(&wgpu::DeviceDescriptor {
        required_limits: wgpu::Limits::downlevel_defaults(),
        memory_hints: wgpu::MemoryHints::MemoryUsage,
        ..Default::default()
    }))?;
    Ok(info.name)
}

/// wgpu's answer. Outside a browser it is there at once.
fn now<T, E: ToString>(answer: impl Future<Output = Result<T, E>>) -> Result<T, String> {
    answer
        .now_or_never()
        .ok_or("wgpu keeps us waiting")?
        .map_err(|e| e.to_string())
}

/// A Wayland surface that is never shown, to try drawing on. It has a connection of its own.
struct Window {
    surface: WlSurface,
    connection: Connection,
}

struct Nothing;

impl Window {
    fn new() -> Result<Window, String> {
        let connection = Connection::connect_to_env().map_err(|e| e.to_string())?;
        let (globals, queue) = registry_queue_init::<Nothing>(&connection).map_err(|e| e.to_string())?;
        let compositor: WlCompositor = globals
            .bind(&queue.handle(), 1..=4, ())
            .map_err(|e| e.to_string())?;
        let surface = compositor.create_surface(&queue.handle(), ());
        Ok(Window { surface, connection })
    }

    fn target(&self) -> Result<wgpu::SurfaceTargetUnsafe, String> {
        let display = NonNull::new(self.connection.backend().display_ptr().cast());
        let surface = NonNull::new(self.surface.id().as_ptr().cast());
        let (Some(display), Some(surface)) = (display, surface) else {
            return Err("no Wayland display".into());
        };
        Ok(wgpu::SurfaceTargetUnsafe::RawHandle {
            raw_display_handle: rwh::WaylandDisplayHandle::new(display).into(),
            raw_window_handle: rwh::WaylandWindowHandle::new(surface).into(),
        })
    }
}

impl Dispatch<WlRegistry, GlobalListContents> for Nothing {
    fn event(
        _: &mut Self,
        _: &WlRegistry,
        _: <WlRegistry as Proxy>::Event,
        _: &GlobalListContents,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}
delegate_noop!(Nothing: ignore WlCompositor);
delegate_noop!(Nothing: ignore WlSurface);

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_choice_that_was_made_stands() {
        let with = |set: &'static [(&str, &str)]| {
            undecided(|name| set.iter().find(|(n, _)| *n == name).map(|(_, v)| (*v).to_owned()))
        };
        assert!(with(&[]));
        assert!(with(&[("ICED_BACKEND", "wgpu,tiny-skia")]));
        assert!(!with(&[("ICED_BACKEND", "tiny-skia")]));
        assert!(!with(&[("WGPU_BACKEND", "gl")]));
        assert!(!with(&[("WGPU_BACKEND", "vulkan")]));
        assert!(!with(&[("WAYLAND_SOCKET", "5")]));
    }

    /// The only test here that touches the real environment.
    #[test]
    fn started_programs_do_not_inherit_the_choice() {
        let started = || {
            let said = std::process::Command::new("printenv")
                .arg(BACKEND)
                .output()
                .unwrap();
            String::from_utf8(said.stdout).unwrap().trim().to_owned()
        };
        // Someone else's choice stays.
        unsafe { std::env::set_var(BACKEND, "gl") };
        drawing();
        assert_eq!(started(), "gl");

        choose();
        assert_eq!(started(), "vulkan");
        drawing();
        assert_eq!(started(), "");
        assert!(std::env::var_os(BACKEND).is_none());
    }

    /// A virtual machine's OpenGL card comes before a software Vulkan in wgpu's order.
    #[test]
    fn a_software_vulkan_is_not_enough() {
        assert!(real(wgpu::DeviceType::DiscreteGpu));
        assert!(real(wgpu::DeviceType::IntegratedGpu));
        for kind in [
            wgpu::DeviceType::Cpu,
            wgpu::DeviceType::VirtualGpu,
            wgpu::DeviceType::Other,
        ] {
            assert!(!real(kind), "{kind:?}");
        }
    }
}
