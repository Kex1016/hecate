//! xdg-session-management: apps get their windows back where they were.
//!
//! An app names its windows in a session, and hecate keeps how each of them is
//! (`wm/placement/memory.rs`). When the app opens a window by the same name again, it comes up the
//! same way. A sandboxed app only gets at its own sessions.

use smithay::desktop::Window;
use smithay::reexports::wayland_protocols::xdg::shell::server::xdg_toplevel::XdgToplevel;
use smithay::reexports::wayland_server::backend::ClientId;
use smithay::reexports::wayland_server::{Client, DataInit, DisplayHandle, New, Resource, WEnum};
use smithay::wayland::{Dispatch2, GlobalDispatch2};

use super::EmptyData;
use crate::state::{ClientState, State};
use crate::wm::WindowExt;
use crate::wm::placement::memory::WindowState;

#[allow(
    non_upper_case_globals,
    non_camel_case_types,
    unused_imports,
    missing_docs,
    clippy::all
)]
pub mod server {
    use smithay::reexports::wayland_protocols::xdg::shell::server::*;
    use smithay::reexports::wayland_server;
    use smithay::reexports::wayland_server::protocol::*;

    pub mod __interfaces {
        use smithay::reexports::wayland_protocols::xdg::shell::server::__interfaces::*;
        use smithay::reexports::wayland_server::protocol::__interfaces::*;
        wayland_scanner::generate_interfaces!("protocols/xdg-session-management-v1.xml");
    }
    use self::__interfaces::*;

    wayland_scanner::generate_server_code!("protocols/xdg-session-management-v1.xml");
}

#[cfg(test)]
#[allow(
    non_upper_case_globals,
    non_camel_case_types,
    unused_imports,
    missing_docs,
    clippy::all
)]
pub mod client {
    use smithay::reexports::wayland_protocols::xdg::shell::client::*;
    use wayland_client;
    use wayland_client::protocol::*;

    pub mod __interfaces {
        use smithay::reexports::wayland_protocols::xdg::shell::client::__interfaces::*;
        use wayland_client::protocol::__interfaces::*;
        wayland_scanner::generate_interfaces!("protocols/xdg-session-management-v1.xml");
    }
    use self::__interfaces::*;

    wayland_scanner::generate_client_code!("protocols/xdg-session-management-v1.xml");
}

use server::xdg_session_manager_v1::{self, Reason, XdgSessionManagerV1};
use server::xdg_session_v1::{self, XdgSessionV1};
use server::xdg_toplevel_session_v1::{self, XdgToplevelSessionV1};

const VERSION: u32 = 1;

/// The sessions in use.
#[derive(Debug)]
pub struct SessionManagementState {
    sessions: Vec<Session>,
}

#[derive(Debug)]
struct Session {
    /// The app holds on to it: what it does through others is ignored.
    resource: XdgSessionV1,
    id: String,
    /// The sandboxed app it belongs to.
    owner: Option<String>,
    reason: Reason,
    windows: Vec<Tracked>,
}

#[derive(Debug)]
struct Tracked {
    name: String,
    toplevel: XdgToplevel,
    handle: XdgToplevelSessionV1,
    /// It asked for the state kept under its name, and hasn't had its first configure.
    restore: bool,
}

/// The session a handle's window is in.
#[derive(Debug)]
pub struct HandleData {
    session: XdgSessionV1,
}

impl SessionManagementState {
    pub fn new(display: &DisplayHandle) -> Self {
        display.create_global::<State, XdgSessionManagerV1, _>(VERSION, EmptyData);
        Self { sessions: Vec::new() }
    }

    fn session_mut(&mut self, resource: &XdgSessionV1) -> Option<&mut Session> {
        self.sessions.iter_mut().find(|s| s.resource == *resource)
    }

    fn ids(&self) -> Vec<String> {
        self.sessions.iter().map(|s| s.id.clone()).collect()
    }
}

/// Who may use a session: anyone outside a sandbox, or one sandboxed app.
pub(crate) fn owner_of(client: &Client) -> Option<String> {
    let context = client.get_data::<ClientState>()?.security_context.as_ref()?;
    let part = |s: &Option<String>| s.clone().unwrap_or_default();
    Some(format!(
        "{}/{}",
        part(&context.sandbox_engine),
        part(&context.app_id)
    ))
}

/// Nobody can guess another app's session.
fn new_id() -> String {
    let mut bytes = [0u8; 16];
    // SAFETY: the pointer and the length are those of `bytes`.
    let n = unsafe { libc::getrandom(bytes.as_mut_ptr().cast(), bytes.len(), 0) };
    assert_eq!(n, bytes.len() as isize, "the kernel has random bytes");
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

impl State {
    fn get_session(&mut self, client: &Client, resource: &XdgSessionV1, reason: Reason, id: Option<String>) {
        let owner = owner_of(client);
        // As they are now, for whoever takes over.
        self.note_session_windows();
        let sessions = &mut self.hecate.session_management_state.sessions;
        let mut known = None;
        if let Some(id) = id {
            let live = sessions.iter().position(|s| s.id == id && s.owner == owner);
            if let Some(i) = live {
                sessions.remove(i).resource.replaced();
                known = Some(id);
            } else if self
                .hecate
                .window_memory
                .memory
                .has_session(&id, owner.as_deref())
            {
                known = Some(id);
            }
        }
        let id = match known {
            Some(id) => {
                resource.restored();
                id
            }
            None => {
                let id = new_id();
                resource.created(id.clone());
                id
            }
        };
        sessions.push(Session {
            resource: resource.clone(),
            id,
            owner,
            reason,
            windows: Vec::new(),
        });
    }

    fn track(
        &mut self,
        resource: &XdgSessionV1,
        toplevel: XdgToplevel,
        handle: XdgToplevelSessionV1,
        name: String,
        restore: bool,
    ) {
        use xdg_session_v1::Error;
        let sessions = &mut self.hecate.session_management_state.sessions;
        let Some(i) = sessions.iter().position(|s| s.resource == *resource) else {
            return;
        };
        for s in sessions.iter_mut() {
            s.windows.retain(|w| w.toplevel.is_alive());
        }
        if sessions[i].windows.iter().any(|w| w.name == name) {
            resource.post_error(Error::NameInUse, "another window of the session has this name");
            return;
        }
        if sessions
            .iter()
            .flat_map(|s| &s.windows)
            .any(|w| w.toplevel == toplevel)
        {
            resource.post_error(Error::AlreadyAdded, "the window is in a session already");
            return;
        }
        let surface = self.hecate.xdg_shell_state.get_toplevel(&toplevel);
        if restore && surface.is_some_and(|s| s.is_initial_configure_sent()) {
            resource.post_error(Error::AlreadyMapped, "the window has had its first commit");
            return;
        }
        let session = &mut sessions[i];
        if !restore {
            // A window that starts over under this name.
            let memory = &mut self.hecate.window_memory.memory;
            memory.forget_window(&session.id, &name);
        }
        session.windows.push(Tracked {
            name,
            toplevel,
            handle,
            restore,
        });
    }

    /// What an app's session kept for a window that is about to get its first configure, and
    /// whether it goes back to its workspace and output too.
    pub(crate) fn restore_session_window(&mut self, window: &Window) -> Option<(WindowState, bool)> {
        let toplevel = window.toplevel_surface().xdg_toplevel();
        let sessions = &mut self.hecate.session_management_state.sessions;
        let (session, i) = sessions.iter_mut().find_map(|s| {
            let i = s.windows.iter().position(|w| w.toplevel == *toplevel)?;
            Some((s, i))
        })?;
        let tracked = &mut session.windows[i];
        if !std::mem::take(&mut tracked.restore) {
            return None;
        }
        let memory = &self.hecate.window_memory.memory;
        let state = memory.session_window(&session.id, &tracked.name)?.clone();
        tracked.handle.restored();
        Some((state, session.reason != Reason::Launch))
    }

    /// Keep how the windows of the sessions in use are now.
    pub(crate) fn note_session_windows(&mut self) {
        let sessions = &mut self.hecate.session_management_state.sessions;
        for s in sessions.iter_mut() {
            s.windows.retain(|w| w.toplevel.is_alive());
        }
        if sessions.iter().all(|s| s.windows.is_empty()) {
            return;
        }
        for window in self.hecate.wm.all_workspace_windows() {
            self.note_session_window(&window);
        }
    }

    /// Keep how a mapped window is, if it is in a session.
    pub(crate) fn note_session_window(&mut self, window: &Window) {
        let toplevel = window.toplevel_surface().xdg_toplevel();
        let management = &self.hecate.session_management_state;
        let found = management.sessions.iter().find_map(|s| {
            let tracked = s.windows.iter().find(|w| w.toplevel == *toplevel)?;
            Some((s, tracked.name.as_str()))
        });
        let Some((session, name)) = found else { return };
        let Some((mut state, _)) = self.window_state(window) else {
            return;
        };
        let memory = &mut self.hecate.window_memory.memory;
        // A window that closes may have taken its workspace along.
        if state.workspace.is_none() {
            state.workspace = memory.session_window(&session.id, name).and_then(|w| w.workspace);
        }
        let live = management.ids();
        memory.keep_window(&session.id, session.owner.as_deref(), name, state, &live);
    }
}

impl GlobalDispatch2<XdgSessionManagerV1, State> for EmptyData {
    fn bind(
        &self,
        _state: &mut State,
        _handle: &DisplayHandle,
        _client: &Client,
        resource: New<XdgSessionManagerV1>,
        data_init: &mut DataInit<'_, State>,
    ) {
        data_init.init(resource, EmptyData);
    }
}

impl Dispatch2<XdgSessionManagerV1, State> for EmptyData {
    fn request(
        &self,
        state: &mut State,
        client: &Client,
        manager: &XdgSessionManagerV1,
        request: xdg_session_manager_v1::Request,
        _dhandle: &DisplayHandle,
        data_init: &mut DataInit<'_, State>,
    ) {
        use xdg_session_manager_v1::{Error, Request};
        match request {
            Request::GetSession {
                id,
                reason,
                session_id,
            } => {
                let session = data_init.init(id, EmptyData);
                let WEnum::Value(reason) = reason else {
                    manager.post_error(Error::InvalidReason, "unknown reason");
                    return;
                };
                let sessions = &state.hecate.session_management_state.sessions;
                let mine = |s: &Session| s.resource.client().as_ref() == Some(client);
                if sessions
                    .iter()
                    .any(|s| Some(&s.id) == session_id.as_ref() && mine(s))
                {
                    manager.post_error(Error::InUse, "the app is using this session already");
                    return;
                }
                state.get_session(client, &session, reason, session_id);
            }
            Request::Destroy => (),
        }
    }
}

impl Dispatch2<XdgSessionV1, State> for EmptyData {
    fn request(
        &self,
        state: &mut State,
        _client: &Client,
        resource: &XdgSessionV1,
        request: xdg_session_v1::Request,
        _dhandle: &DisplayHandle,
        data_init: &mut DataInit<'_, State>,
    ) {
        use xdg_session_v1::Request;
        let data = || HandleData {
            session: resource.clone(),
        };
        match request {
            Request::AddToplevel { id, toplevel, name } => {
                let handle = data_init.init(id, data());
                state.track(resource, toplevel, handle, name, false);
            }
            Request::RestoreToplevel { id, toplevel, name } => {
                let handle = data_init.init(id, data());
                state.track(resource, toplevel, handle, name, true);
            }
            Request::RemoveToplevel { name } => {
                if let Some(s) = state.hecate.session_management_state.session_mut(resource) {
                    s.windows.retain(|w| w.name != name);
                    state.hecate.window_memory.memory.forget_window(&s.id, &name);
                }
            }
            Request::Remove => {
                let sessions = &mut state.hecate.session_management_state.sessions;
                if let Some(i) = sessions.iter().position(|s| s.resource == *resource) {
                    let id = sessions.remove(i).id;
                    state.hecate.window_memory.memory.forget_session(&id);
                }
            }
            Request::Destroy => (),
        }
    }

    fn destroyed(&self, state: &mut State, _client: ClientId, resource: &XdgSessionV1) {
        // How the windows are now is what counts, also when the app crashed.
        state.note_session_windows();
        let sessions = &mut state.hecate.session_management_state.sessions;
        sessions.retain(|s| s.resource != *resource);
    }
}

impl Dispatch2<XdgToplevelSessionV1, State> for HandleData {
    fn request(
        &self,
        state: &mut State,
        _client: &Client,
        resource: &XdgToplevelSessionV1,
        request: xdg_toplevel_session_v1::Request,
        _dhandle: &DisplayHandle,
        _data_init: &mut DataInit<'_, State>,
    ) {
        match request {
            xdg_toplevel_session_v1::Request::Rename { name } => {
                let management = &mut state.hecate.session_management_state;
                let Some(session) = management.session_mut(&self.session) else {
                    return;
                };
                session.windows.retain(|w| w.toplevel.is_alive());
                let Some(i) = session.windows.iter().position(|w| w.handle == *resource) else {
                    return;
                };
                if session.windows.iter().any(|w| w.name == name) {
                    self.session.post_error(
                        xdg_session_v1::Error::NameInUse,
                        "another window of the session has this name",
                    );
                    return;
                }
                let old = std::mem::replace(&mut session.windows[i].name, name.clone());
                let memory = &mut state.hecate.window_memory.memory;
                memory.rename_window(&session.id, &old, &name);
            }
            xdg_toplevel_session_v1::Request::Destroy => (),
        }
    }
}
