//! Dims the screens a little before they lock or turn off (`power.dim`), as a warning that a
//! touch of anything takes back.
//!
//! A black see-through layer surface over every output, drawn by a connection of its own that
//! lives as long as the dimming: closing it takes the surfaces away. It takes no keys and no
//! clicks, and no backlight is touched, so it works on monitors without one and nothing is left
//! dark if the shell dies. The lock screen covers it (the service also ends it there).

use wayland_client::globals::{GlobalListContents, registry_queue_init};
use wayland_client::protocol::{wl_buffer, wl_compositor, wl_output, wl_region, wl_registry, wl_surface};
use wayland_client::{Connection, Dispatch, Proxy, QueueHandle, delegate_noop};
use wayland_protocols::wp::single_pixel_buffer::v1::client::wp_single_pixel_buffer_manager_v1::WpSinglePixelBufferManagerV1;
use wayland_protocols::wp::viewporter::client::{wp_viewport::WpViewport, wp_viewporter::WpViewporter};
use wayland_protocols_wlr::layer_shell::v1::client::{zwlr_layer_shell_v1, zwlr_layer_surface_v1};

/// The layer surfaces' namespace, for layer rules.
pub const NAMESPACE: &str = "hecate-dim";

/// How dark: the share of black over the picture.
const DARKNESS: f64 = 0.6;

/// The dimming while it is up; dropping it brings the light back.
pub struct Dim {
    _conn: Connection,
    /// How many outputs it covers.
    pub outputs: usize,
}

struct Layer {
    surface: wl_surface::WlSurface,
    viewport: WpViewport,
}

#[derive(Default)]
struct Client {
    layers: Vec<Layer>,
    pixel: Option<wl_buffer::WlBuffer>,
    mapped: usize,
}

impl Dim {
    /// Cover every output. Blocks for a few round trips to the compositor.
    pub fn open() -> Result<Dim, String> {
        let conn = Connection::connect_to_env().map_err(|e| format!("no Wayland: {e}"))?;
        let (globals, mut queue) = registry_queue_init::<Client>(&conn).map_err(|e| e.to_string())?;
        let qh = queue.handle();
        let missing = |e: wayland_client::globals::BindError| e.to_string();
        let compositor: wl_compositor::WlCompositor = globals.bind(&qh, 1..=4, ()).map_err(missing)?;
        let shell: zwlr_layer_shell_v1::ZwlrLayerShellV1 = globals.bind(&qh, 1..=4, ()).map_err(missing)?;
        let viewporter: WpViewporter = globals.bind(&qh, 1..=1, ()).map_err(missing)?;
        let pixels: WpSinglePixelBufferManagerV1 = globals.bind(&qh, 1..=1, ()).map_err(missing)?;
        // premultiplied: black is 0 whatever its alpha
        let alpha = (DARKNESS * f64::from(u32::MAX)) as u32;
        let mut client = Client {
            pixel: Some(pixels.create_u32_rgba_buffer(0, 0, 0, alpha, &qh, ())),
            ..Client::default()
        };
        let outputs: Vec<(u32, u32)> = globals.contents().with_list(|list| {
            list.iter()
                .filter(|g| g.interface == wl_output::WlOutput::interface().name)
                .map(|g| (g.name, g.version.min(4)))
                .collect()
        });
        for (name, version) in outputs {
            let output: wl_output::WlOutput = globals.registry().bind(name, version, &qh, ());
            let surface = compositor.create_surface(&qh, ());
            // no input: whatever wakes the screens also lands where it was aimed
            let nothing = compositor.create_region(&qh, ());
            surface.set_input_region(Some(&nothing));
            nothing.destroy();
            let layer = shell.get_layer_surface(
                &surface,
                Some(&output),
                zwlr_layer_shell_v1::Layer::Overlay,
                NAMESPACE.into(),
                &qh,
                client.layers.len(),
            );
            layer.set_anchor(zwlr_layer_surface_v1::Anchor::all());
            // under the bar too
            layer.set_exclusive_zone(-1);
            layer.set_keyboard_interactivity(zwlr_layer_surface_v1::KeyboardInteractivity::None);
            surface.commit();
            let viewport = viewporter.get_viewport(&surface, &qh, ());
            client.layers.push(Layer { surface, viewport });
        }
        // the sizes, then the pixels
        for _ in 0..2 {
            queue.roundtrip(&mut client).map_err(|e| e.to_string())?;
        }
        Ok(Dim {
            _conn: conn,
            outputs: client.mapped,
        })
    }
}

impl Dispatch<zwlr_layer_surface_v1::ZwlrLayerSurfaceV1, usize> for Client {
    fn event(
        client: &mut Client,
        layer: &zwlr_layer_surface_v1::ZwlrLayerSurfaceV1,
        event: zwlr_layer_surface_v1::Event,
        index: &usize,
        _: &Connection,
        _: &QueueHandle<Client>,
    ) {
        let zwlr_layer_surface_v1::Event::Configure {
            serial,
            width,
            height,
        } = event
        else {
            return;
        };
        layer.ack_configure(serial);
        let Some(l) = client.layers.get(*index) else {
            return;
        };
        let (Ok(w @ 1..), Ok(h @ 1..)) = (i32::try_from(width), i32::try_from(height)) else {
            return;
        };
        l.viewport.set_destination(w, h);
        l.surface.attach(client.pixel.as_ref(), 0, 0);
        l.surface.damage(0, 0, i32::MAX, i32::MAX);
        l.surface.commit();
        client.mapped += 1;
    }
}

impl Dispatch<wl_registry::WlRegistry, GlobalListContents> for Client {
    fn event(
        _: &mut Client,
        _: &wl_registry::WlRegistry,
        _: wl_registry::Event,
        _: &GlobalListContents,
        _: &Connection,
        _: &QueueHandle<Client>,
    ) {
    }
}

delegate_noop!(Client: wl_compositor::WlCompositor);
delegate_noop!(Client: wl_region::WlRegion);
delegate_noop!(Client: WpViewporter);
delegate_noop!(Client: WpViewport);
delegate_noop!(Client: WpSinglePixelBufferManagerV1);
delegate_noop!(Client: zwlr_layer_shell_v1::ZwlrLayerShellV1);
delegate_noop!(Client: ignore wl_surface::WlSurface);
delegate_noop!(Client: ignore wl_output::WlOutput);
delegate_noop!(Client: ignore wl_buffer::WlBuffer);

/// Turns the dimming on and off without blocking the service.
#[derive(Default)]
pub struct Dimmer(Option<tokio::task::JoinHandle<Option<Dim>>>);

impl Dimmer {
    pub fn set(&mut self, on: bool) {
        match (on, self.0.take()) {
            (true, None) => {
                self.0 = Some(tokio::task::spawn_blocking(|| match Dim::open() {
                    Ok(d) => {
                        tracing::debug!("idle: dimmed {} outputs", d.outputs);
                        Some(d)
                    }
                    Err(e) => {
                        tracing::warn!("idle: can't dim the screens: {e}");
                        None
                    }
                }));
            }
            // still opening or not: it goes once it is there
            (false, Some(open)) => {
                crate::services::hub::runtime().spawn(async move { drop(open.await) });
            }
            (_, same) => self.0 = same,
        }
    }
}

impl Drop for Dimmer {
    fn drop(&mut self) {
        // The runtime is still there: the service's task is what is dropped.
        self.set(false);
    }
}
