//! The app's window as the chooser's parent (xdg-foreign v2, which hecate serves): the
//! frontend's `parent_window` is `wayland:<handle>`, the handle the app exported. hecate then
//! treats the chooser as that window's dialog (it opens on its output, centred over it).
//!
//! It stands on the window's own connection, as drag and drop does (`hecate_mpv::wl`), with
//! an event queue of its own; nothing here needs dispatching after the import.

use hecate_mpv::wl::{ForeignWindow, RawHandles};
use wayland_client::protocol::wl_registry;
use wayland_client::{Connection, Dispatch, EventQueue, QueueHandle};
use wayland_protocols::xdg::foreign::zv2::client::{zxdg_imported_v2, zxdg_importer_v2};

/// Keeps the import alive; drop it before the window closes.
pub struct Parent {
    _conn: Connection,
    _queue: EventQueue<State>,
    imported: zxdg_imported_v2::ZxdgImportedV2,
    importer: zxdg_importer_v2::ZxdgImporterV2,
}

impl Drop for Parent {
    fn drop(&mut self) {
        self.imported.destroy();
        self.importer.destroy();
        let _ = self._conn.flush();
    }
}

#[derive(Default)]
pub struct State {
    importer: Option<zxdg_importer_v2::ZxdgImporterV2>,
    gone: bool,
}

impl Dispatch<wl_registry::WlRegistry, ()> for State {
    fn event(
        state: &mut Self,
        registry: &wl_registry::WlRegistry,
        event: wl_registry::Event,
        _: &(),
        _: &Connection,
        qh: &QueueHandle<Self>,
    ) {
        if let wl_registry::Event::Global { name, interface, .. } = event
            && interface == "zxdg_importer_v2"
        {
            state.importer = Some(registry.bind(name, 1, qh, ()));
        }
    }
}

impl Dispatch<zxdg_importer_v2::ZxdgImporterV2, ()> for State {
    fn event(
        _: &mut Self,
        _: &zxdg_importer_v2::ZxdgImporterV2,
        _: zxdg_importer_v2::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<zxdg_imported_v2::ZxdgImportedV2, ()> for State {
    fn event(
        state: &mut Self,
        _: &zxdg_imported_v2::ZxdgImportedV2,
        event: zxdg_imported_v2::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let zxdg_imported_v2::Event::Destroyed = event {
            state.gone = true;
        }
    }
}

/// Make the window `h` a child of the toplevel exported as `handle`.
///
/// # Safety
/// `h` must be the live window's handles, taken on iced's thread, and the result dropped
/// before that window closes.
pub unsafe fn set(h: RawHandles, handle: &str) -> Result<Parent, String> {
    let fw = unsafe { ForeignWindow::new(h) }.map_err(|e| e.to_string())?;
    let conn = fw.conn;
    let mut queue: EventQueue<State> = conn.new_event_queue();
    let qh = queue.handle();
    conn.display().get_registry(&qh, ());
    let mut state = State::default();
    queue.roundtrip(&mut state).map_err(|e| e.to_string())?;
    let importer = state
        .importer
        .clone()
        .ok_or("the compositor has no xdg-foreign v2 importer")?;
    let imported = importer.import_toplevel(handle.to_owned(), &qh, ());
    imported.set_parent_of(&fw.surface);
    queue.roundtrip(&mut state).map_err(|e| e.to_string())?;
    if state.gone {
        imported.destroy();
        importer.destroy();
        let _ = conn.flush();
        return Err(format!("the app's window {handle:?} isn't exported (or is gone)"));
    }
    Ok(Parent {
        _conn: conn,
        _queue: queue,
        imported,
        importer,
    })
}
