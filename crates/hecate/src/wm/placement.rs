//! Where an app's window was last time, and how a window comes back.
//!
//! A window that hecate has seen before opens where it was: the app says which one it is
//! (xdg-session-management), or it was open when the last session ended and its app was opened
//! again ([`returning`]), or its app had a window there before. Window rules win over all of it.

pub mod memory;
pub mod returning;

use std::cell::RefCell;
use std::path::Path;

use smithay::desktop::Window;
use smithay::output::Output;
use smithay::reexports::wayland_server::Resource;
use smithay::utils::{Logical, Point, Rectangle};

use self::memory::{Memory, Place, WindowState, Writer, title_hash};
use self::returning::Returning;
use super::geometry::clamp_into;
use super::snap::layout::Zone;
use super::takeover::{is_fitted, move_rect, room};
use super::window::{Maximized, clamp_size};
use super::{WindowExt, Wm};
use crate::protocols::session_management::owner_of;
use crate::state::{ClientState, State};
use crate::virtual_output::{Home, is_virtual};

/// What hecate remembers about windows, and the file it is kept in.
#[derive(Debug, Default)]
pub struct WindowMemory {
    pub memory: Memory,
    pub returning: Returning,
    /// None: nothing is kept after this run.
    writer: Option<Writer>,
    written: Memory,
}

impl WindowMemory {
    /// Go on from the file at `path`, and keep it up to date.
    pub fn open(&mut self, path: &Path) {
        self.written = Memory::load(path);
        self.start_from(self.written.clone());
        match Writer::new(path.to_owned()) {
            Ok(writer) => self.writer = Some(writer),
            Err(e) => tracing::warn!("not remembering windows: {e}"),
        }
    }

    pub(crate) fn start_from(&mut self, memory: Memory) {
        self.memory = memory;
        self.returning = Returning::new(&mut self.memory.last);
    }

    fn save(&mut self) {
        if let Some(writer) = &self.writer
            && self.memory != self.written
        {
            writer.send(self.memory.body());
            self.written = self.memory.clone();
        }
    }
}

/// How a window opens, looked up once, before its first configure.
#[derive(Debug, Clone, Default)]
struct Opening {
    /// Whose places it uses ([`places_of`]).
    app: String,
    title: String,
    /// The only window of its app.
    first: bool,
    place: Option<Place>,
    maximized: Maximized,
    snapped: Option<Zone>,
    /// Back to where it was open, not only to its place on the screen in use.
    back: Option<Back>,
    /// Its place when it opened, until it leaves that: only a window that was moved or resized has
    /// something to remember.
    opened: Option<Place>,
}

#[derive(Debug, Clone, PartialEq)]
struct Back {
    output: Option<String>,
    workspace: Option<usize>,
    minimized: bool,
}

type OpeningCell = RefCell<Option<Opening>>;

fn opening(window: &Window) -> std::cell::RefMut<'_, Option<Opening>> {
    let cell: &OpeningCell = window.user_data().get_or_insert(|| RefCell::new(None));
    cell.borrow_mut()
}

/// Whether an app draws this window at one size only: a splash screen, a small dialog.
fn is_fixed_size(window: &Window) -> bool {
    let min = window.min_size();
    min.w > 0 && min.h > 0 && min == window.max_size()
}

/// The Flatpak app a window belongs to.
fn sandbox_app_id(window: &Window) -> Option<String> {
    let client = window.toplevel()?.wl_surface().client()?;
    let context = client.get_data::<ClientState>()?.security_context.as_ref()?;
    context.app_id.clone()
}

/// The app whose places a window uses. Any app can give its windows another app's id, so what runs
/// in a sandbox goes by the sandbox's own name for it.
fn places_of(window: &Window) -> String {
    let client = window.toplevel().and_then(|t| t.wl_surface().client());
    client
        .and_then(|c| owner_of(&c))
        .unwrap_or_else(|| window.app_id())
}

impl State {
    /// Look up how a new window opens, before its first configure.
    pub(crate) fn recall_window(&mut self, window: &Window) {
        *opening(window) = None;
        if window.toplevel_surface().parent().is_some() {
            return;
        }
        let app = places_of(window);
        let title = title_hash(&format!(
            "{}\n{}",
            window.title(),
            window.tag().unwrap_or_default()
        ));
        let first = !is_fixed_size(window)
            && !self.hecate.wm.all_windows().any(|w| {
                w != window
                    && places_of(w) == app
                    && w.toplevel_surface().parent().is_none()
                    && !is_fixed_size(w)
            });

        let session = self.restore_session_window(window);
        let last =
            self.hecate
                .window_memory
                .returning
                .claim(&window.app_id(), sandbox_app_id(window), &title);
        let back = last.is_some() || session.as_ref().is_some_and(|(_, back)| *back);
        let state = session.map(|(state, _)| state).or(last).unwrap_or_default();
        let place = state.place.or_else(|| {
            let known = self.hecate.window_memory.memory.place(&app, &title, first);
            known.filter(|_| self.hecate.config.placement.remember)
        });
        *opening(window) = Some(Opening {
            app,
            title,
            first,
            place,
            maximized: state.maximized,
            snapped: state.zone(),
            back: back.then_some(Back {
                output: state.output,
                workspace: state.workspace,
                minimized: state.minimized,
            }),
            opened: None,
        });
    }

    /// Where `window` should open on `output`: its content, without the frame. Asked before its
    /// first configure, for the size, and again when it maps, for the position. None for a window
    /// with a parent (a dialog). Window rules win over it.
    pub(crate) fn remembered_place(
        &self,
        window: &Window,
        output: &Output,
    ) -> Option<Rectangle<i32, Logical>> {
        let place = opening(window).as_ref()?.place?;
        let from = place.screen();
        let to = Wm::output_geometry(output);
        let room = room(output, &self.hecate.config);
        let mut rect = place.rect();
        rect.size = clamp_size(window, rect.size);
        if from.size == to.size {
            rect.loc += to.loc;
        } else {
            rect = move_rect(rect, Some(from), to);
        }
        // Larger than this screen has room for: as large as fits, frame included.
        let usable = Wm::usable_area(output, &self.hecate.config);
        if rect.size.w > usable.size.w {
            rect.size.w = room.size.w;
        }
        if rect.size.h > usable.size.h {
            rect.size.h = room.size.h;
        }
        let area = if rect.size.w == room.size.w || rect.size.h == room.size.h {
            room
        } else {
            usable
        };
        rect.loc = clamp_into(area, rect);
        Some(rect)
    }

    /// What of the screen `window` filled.
    pub(crate) fn remembered_fit(&self, window: &Window) -> (Maximized, Option<Zone>) {
        let opening = opening(window);
        opening
            .as_ref()
            .map_or((Maximized::No, None), |o| (o.maximized, o.snapped))
    }

    /// The output `window` goes back to.
    pub(crate) fn remembered_output(&self, window: &Window) -> Option<Output> {
        let name = opening(window).as_ref()?.back.as_ref()?.output.clone()?;
        let wm = &self.hecate.wm;
        let output = wm.output_by_name(&name)?;
        (!wm.barred.contains(output)).then(|| output.clone())
    }

    /// The workspace `window` goes back to on `output`.
    pub(crate) fn remembered_workspace(&mut self, window: &Window, output: &Output) -> Option<u64> {
        let back = opening(window).as_ref()?.back.clone()?;
        let hecate = &mut self.hecate;
        // Another monitor than its own has workspaces of its own.
        if back.output.is_some_and(|name| name != output.name()) {
            return None;
        }
        let index = back.workspace?;
        hecate
            .window_memory
            .returning
            .workspace(&mut hecate.wm, output, index)
    }

    /// Whether `window` comes back to where it was open: then it doesn't bring its workspace into
    /// view.
    pub(crate) fn comes_back(&self, window: &Window) -> bool {
        opening(window).as_ref().is_some_and(|o| o.back.is_some())
    }

    /// Whether it comes back minimized.
    pub(crate) fn comes_back_minimized(&self, window: &Window) -> bool {
        let opening = opening(window);
        let back = opening.as_ref().and_then(|o| o.back.as_ref());
        back.is_some_and(|b| b.minimized)
    }

    /// `rect` for a new window of the app in workspace `ws_id`, moved aside when another of its
    /// windows is right there.
    pub(crate) fn beside_its_own(
        &self,
        window: &Window,
        ws_id: u64,
        mut rect: Rectangle<i32, Logical>,
    ) -> Point<i32, Logical> {
        let app = window.app_id();
        let wm = &self.hecate.wm;
        let on = |o: &&Output| Wm::output_geometry(o).overlaps(rect);
        let (Some(ws), Some(output)) = (wm.workspace(ws_id), wm.outputs().find(on)) else {
            return rect.loc;
        };
        if self.comes_back(window) {
            return rect.loc;
        }
        let taken: Vec<Point<i32, Logical>> = ws
            .windows
            .iter()
            .filter(|w| w.app_id() == app)
            .map(|w| w.data().loc)
            .collect();
        let usable = Wm::usable_area(output, &self.hecate.config);
        let step = Point::from(<(i32, i32)>::from(self.hecate.config.placement.cascade_offset));
        // Each step leaves one of them behind, or ends at the edge.
        for _ in 0..taken.len() {
            if !taken.contains(&rect.loc) {
                break;
            }
            rect.loc = clamp_into(usable, Rectangle::new(rect.loc + step, rect.size));
        }
        rect.loc
    }

    /// A window opened: from here on a change of its place is the user's, or its app's.
    pub(crate) fn note_opened_place(&mut self, window: &Window) {
        let place = self.window_state(window).and_then(|(s, _)| s.place);
        if let Some(o) = opening(window).as_mut() {
            o.opened = place;
        }
    }

    /// The user finished moving or resizing `window`, or it is closing. After a resize this comes
    /// with the commit in which the client took the last size, so the geometry is the final one
    /// (a client that never takes it exactly is only remembered when it closes). A closing window
    /// is off its workspace already, but its data and geometry are still the last ones.
    pub(crate) fn remember_place(&mut self, window: &Window) {
        if !self.hecate.config.placement.remember || window.toplevel_surface().parent().is_some() {
            return;
        }
        let Some((state, home)) = self.window_state(window) else {
            return;
        };
        // Moved because its monitor is gone or taken over, not by the user.
        let Some(place) = state.place.filter(|_| home) else {
            return;
        };
        let mut opening = opening(window);
        let Some(o) = opening.as_mut() else { return };
        if o.opened == Some(place) {
            return;
        }
        o.opened = None;
        let memory = &mut self.hecate.window_memory.memory;
        memory.remember(&o.app, &o.title, o.first, place);
    }

    /// How a mapped window is now, and whether it is on a monitor of its own choosing. One whose
    /// monitor sleeps, or is taken over by a virtual output, is as it was there.
    pub(crate) fn window_state(&self, window: &Window) -> Option<(WindowState, bool)> {
        let wm = &self.hecate.wm;
        let size = window.geometry().size;
        if size.is_empty() {
            return None;
        }
        let away = self.home_of(window);
        let d = window.data();
        let mut state = WindowState {
            maximized: d.maximized,
            minimized: d.minimized,
            snapped: d.snapped.map(|z| [z.x0, z.y0, z.x1, z.y1]),
            workspace: wm.workspace_index(d.workspace),
            ..WindowState::default()
        };
        let own = |fitted: bool, restore: Option<Rectangle<i32, Logical>>, loc| {
            if fitted {
                restore
            } else {
                Some(Rectangle::new(loc, size))
            }
        };
        if let Some(home) = away {
            state.place = own(home.fitted, home.restore, home.loc).map(|r| Place::new(r, home.area));
            state.output = home.output.clone();
            state.workspace = home.ws_index.or(state.workspace);
            return Some((state, false));
        }
        let rect = own(is_fitted(&d), d.restore, d.loc);
        drop(d);
        let output = wm.output_for_window(window)?;
        if is_virtual(output) {
            state.workspace = None;
            return Some((state, false));
        }
        let area = Wm::output_geometry(output);
        state.place = rect.map(|r| Place::new(r, area));
        state.output = Some(output.name());
        Some((state, true))
    }

    /// Where a window belongs that is somewhere else because its monitor is gone or taken over.
    fn home_of(&self, window: &Window) -> Option<Home> {
        let virt = &self.hecate.virtual_outputs;
        let away = virt.away.iter().find(|a| a.window == *window);
        if let Some(a) = away.filter(|a| self.hecate.wm.is_where_put(a)) {
            return Some(a.home.clone());
        }
        let taken = virt.iter().filter_map(|v| v.takeover.as_ref());
        taken
            .chain(virt.parked.as_ref().map(|p| &p.takeover))
            .flat_map(|t| &t.homes)
            .find(|(w, _)| w == window)
            .map(|(_, home)| home.clone())
    }

    /// Once a second: note how the windows are, and write down what changed.
    pub(crate) fn note_windows(&mut self) {
        self.note_session_windows();
        self.note_open_windows();
        self.hecate.window_memory.save();
    }

    /// The session ends.
    pub(crate) fn save_windows(&mut self) {
        self.hecate.window_memory.memory.last.reopening = false;
        self.note_windows();
        // Dropping the writer waits for the file.
        self.hecate.window_memory.writer = None;
    }

    pub(crate) fn save_window_memory(&mut self) {
        self.hecate.window_memory.save();
    }

    /// A window closed, or its app took it off the screen: a new one starts over.
    pub(crate) fn window_state_ends(&mut self, window: &Window) {
        self.remember_place(window);
        self.note_session_window(window);
        self.note_open_windows();
        *opening(window) = None;
    }
}
