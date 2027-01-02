//! The control socket.

use std::io::{ErrorKind, Read, Write};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::PathBuf;

use hecate_ipc::{self as ipc, Event, Payload, Reply, Request};
use smithay::desktop::Window;
use smithay::reexports::calloop::generic::Generic;
use smithay::reexports::calloop::timer::{TimeoutAction, Timer};
use smithay::reexports::calloop::{Interest, Mode, PostAction, RegistrationToken};

use crate::state::State;

/// Max bytes buffered for a slow client before it's dropped.
const MAX_OUTGOING: usize = 4 * 1024 * 1024;

pub struct IpcServer {
    pub path: PathBuf,
    next_id: u64,
    clients: Vec<IpcClient>,
    /// Last snapshot sent to event streams, to send only changes.
    last: Snapshot,
    /// Input-activity throttle and the hidden pointer.
    pub activity: super::activity::Activity,
    /// Shortcuts clients registered (`shortcuts register`), and which of them are down.
    pub shortcuts: crate::input::shortcuts::Shortcuts,
    /// The `chord` request that is reading the keyboard.
    pub chord: Option<crate::input::chord::Waiting>,
    /// How many there were.
    pub chord_serial: u64,
}

#[derive(Default, PartialEq)]
struct Snapshot {
    windows: String,
    workspaces: String,
    outputs: String,
    focused_window: Option<u64>,
    focused_output: Option<String>,
    layouts: String,
    locked: bool,
    captures: String,
    accessibility: ipc::Accessibility,
    caps_lock: bool,
}

struct IpcClient {
    id: u64,
    stream: UnixStream,
    token: Option<RegistrationToken>,
    inbuf: Vec<u8>,
    outbuf: Vec<u8>,
    event_stream: bool,
    key_stream: bool,
    activity_stream: bool,
    /// Waiting for a pick; the reply goes out when the user clicks.
    pending_pick: Option<ipc::PickKind>,
    closed: bool,
    /// `remote eis`: after the reply, the connection belongs to this session's EIS server.
    handover: Option<u64>,
}

impl IpcServer {
    /// Bind the socket and export `HECATE_SOCKET`.
    pub fn start(state: &mut State) -> anyhow::Result<()> {
        let runtime =
            std::env::var("XDG_RUNTIME_DIR").map_err(|_| anyhow::anyhow!("XDG_RUNTIME_DIR is not set"))?;
        let display = state.hecate.socket_name.clone().unwrap_or_else(|| "none".into());
        let path = PathBuf::from(ipc::socket_path(&runtime, &display, std::process::id()));
        Self::listen(state, path.clone())?;
        let path_str = path.to_string_lossy().into_owned();
        crate::utils::set_child_env(ipc::SOCKET_ENV, Some(&path_str));
        // SAFETY: set during startup before other threads read the environment.
        unsafe {
            std::env::set_var(ipc::SOCKET_ENV, &path_str);
        }
        tracing::info!("IPC socket at {path_str}");
        Ok(())
    }

    /// Bind the socket at `path` and serve it, without exporting it.
    pub(crate) fn listen(state: &mut State, path: PathBuf) -> anyhow::Result<()> {
        let _ = std::fs::remove_file(&path);
        let listener = UnixListener::bind(&path)?;
        listener.set_nonblocking(true)?;
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600))?;

        state
            .hecate
            .event_loop
            .insert_source(
                Generic::new(listener, Interest::READ, Mode::Level),
                |_, listener, state| {
                    loop {
                        match listener.accept() {
                            Ok((stream, _)) => state.ipc_accept(stream),
                            Err(e) if e.kind() == ErrorKind::WouldBlock => break,
                            Err(e) => {
                                tracing::warn!("IPC accept error: {e}");
                                break;
                            }
                        }
                    }
                    Ok(PostAction::Continue)
                },
            )
            .map_err(|e| anyhow::anyhow!("inserting IPC listener: {e}"))?;
        state.hecate.ipc = Some(IpcServer {
            path,
            next_id: 1,
            clients: Vec::new(),
            last: Snapshot::default(),
            activity: Default::default(),
            shortcuts: Default::default(),
            chord: None,
            chord_serial: 0,
        });
        Ok(())
    }
}

impl IpcServer {
    pub fn has_activity_streams(&self) -> bool {
        self.clients.iter().any(|c| c.activity_stream && !c.closed)
    }

    /// The process at the other end of connection `id`.
    pub fn peer_pid(&self, id: u64) -> Option<i32> {
        let client = self.clients.iter().find(|c| c.id == id)?;
        crate::input::shortcuts::peer_pid(&client.stream)
    }
}

impl Drop for IpcServer {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.path);
    }
}

impl State {
    fn ipc_accept(&mut self, stream: UnixStream) {
        if let Err(err) = stream.set_nonblocking(true) {
            tracing::warn!("IPC: {err}");
            return;
        }
        let Some(server) = self.hecate.ipc.as_mut() else {
            return;
        };
        let id = server.next_id;
        server.next_id += 1;
        let Ok(read_half) = stream.try_clone() else {
            return;
        };
        let token = self
            .hecate
            .event_loop
            .insert_source(
                Generic::new(read_half, Interest::READ, Mode::Level),
                move |_, s, state| {
                    // SAFETY: we only read from the stream.
                    let stream = unsafe { s.get_mut() };
                    Ok(state.ipc_readable(id, stream))
                },
            )
            .ok();
        server.clients.push(IpcClient {
            id,
            stream,
            token,
            inbuf: Vec::new(),
            outbuf: Vec::new(),
            event_stream: false,
            key_stream: false,
            activity_stream: false,
            pending_pick: None,
            closed: false,
            handover: None,
        });
    }

    fn ipc_readable(&mut self, id: u64, stream: &mut UnixStream) -> PostAction {
        let mut buf = [0u8; 4096];
        let mut lines = Vec::new();
        let mut eof = false;
        loop {
            match stream.read(&mut buf) {
                Ok(0) => {
                    eof = true;
                    break;
                }
                Ok(n) => {
                    let Some(client) = self.ipc_client(id) else {
                        return PostAction::Remove;
                    };
                    client.inbuf.extend_from_slice(&buf[..n]);
                    while let Some(pos) = client.inbuf.iter().position(|b| *b == b'\n') {
                        let line: Vec<u8> = client.inbuf.drain(..=pos).collect();
                        lines.push(line);
                    }
                    if client.inbuf.len() > MAX_OUTGOING {
                        eof = true;
                        break;
                    }
                }
                Err(e) if e.kind() == ErrorKind::WouldBlock => break,
                Err(_) => {
                    eof = true;
                    break;
                }
            }
        }
        let mut lines = lines.into_iter();
        while let Some(line) = lines.next() {
            let text = String::from_utf8_lossy(&line);
            let text = text.trim();
            if text.is_empty() {
                continue;
            }
            let reply = match serde_json::from_str::<Request>(text) {
                Ok(req) => self.ipc_handle(id, req),
                Err(err) => Some(Reply::error(format!("invalid request: {err}"))),
            };
            if let Some(reply) = reply {
                self.ipc_send(id, &reply);
            }
            if let Some(session) = self.ipc_client(id).and_then(|c| c.handover) {
                // nothing may follow the request before its reply was read
                let clean = lines.next().is_none() && self.ipc_client(id).is_some_and(|c| c.inbuf.is_empty());
                return self.ipc_hand_over(id, session, clean);
            }
        }
        if eof {
            if let Some(client) = self.ipc_client(id) {
                client.closed = true;
            }
            return PostAction::Remove;
        }
        PostAction::Continue
    }

    fn ipc_client(&mut self, id: u64) -> Option<&mut IpcClient> {
        self.hecate.ipc.as_mut()?.clients.iter_mut().find(|c| c.id == id)
    }

    /// Send one line to connection `id` only (a `Shortcut` event to the client that owns it).
    pub fn ipc_send_to<T: serde::Serialize>(&mut self, id: u64, value: &T) {
        self.ipc_send(id, value);
    }

    fn ipc_send<T: serde::Serialize>(&mut self, id: u64, value: &T) {
        let Ok(mut line) = serde_json::to_vec(value) else {
            return;
        };
        line.push(b'\n');
        if let Some(client) = self.ipc_client(id) {
            client.outbuf.extend_from_slice(&line);
            if client.outbuf.len() > MAX_OUTGOING {
                client.closed = true;
            }
        }
        self.ipc_flush();
    }

    /// Write buffered output; drop closed clients. Called every loop iteration.
    pub fn ipc_flush(&mut self) {
        let Some(server) = self.hecate.ipc.as_mut() else {
            return;
        };
        for client in &mut server.clients {
            while !client.outbuf.is_empty() && !client.closed {
                match client.stream.write(&client.outbuf) {
                    Ok(0) => client.closed = true,
                    Ok(n) => {
                        client.outbuf.drain(..n);
                    }
                    Err(e) if e.kind() == ErrorKind::WouldBlock => break,
                    Err(_) => client.closed = true,
                }
            }
        }
        let closed: Vec<(u64, Option<RegistrationToken>)> = server
            .clients
            .iter_mut()
            .filter(|c| c.closed)
            .map(|c| (c.id, c.token.take()))
            .collect();
        for (id, _) in &closed {
            server.shortcuts.connection_closed(*id);
        }
        server.clients.retain(|c| !c.closed);
        let ids: Vec<u64> = closed.iter().map(|(id, _)| *id).collect();
        for t in closed.into_iter().filter_map(|(_, t)| t) {
            self.hecate.event_loop.remove(t);
        }
        for id in ids {
            self.remote_connection_closed(id);
            self.chord_connection_closed(id);
        }
    }

    /// `remote eis` was answered: write the reply now, then the socket is the EIS server's.
    /// `clean`: nothing came after the request (anything that did would be the app's EI bytes
    /// read as IPC, so the connection is dropped instead).
    fn ipc_hand_over(&mut self, id: u64, session: u64, clean: bool) -> PostAction {
        let Some(server) = self.hecate.ipc.as_mut() else {
            return PostAction::Remove;
        };
        let Some(pos) = server.clients.iter().position(|c| c.id == id) else {
            return PostAction::Remove;
        };
        // the read source is this one: returning Remove takes it away
        let mut client = server.clients.remove(pos);
        if !clean {
            tracing::warn!("remote: connection {id} sent more after `remote eis`; dropped");
            return PostAction::Remove;
        }
        let _ = client.stream.set_nonblocking(false);
        let _ = client
            .stream
            .set_write_timeout(Some(std::time::Duration::from_millis(500)));
        if client.stream.write_all(&client.outbuf).is_err() {
            return PostAction::Remove;
        }
        let _ = client.stream.set_nonblocking(true);
        self.remote_eis_attach(session, client.stream);
        PostAction::Remove
    }

    fn ipc_remote(&mut self, id: u64, request: ipc::Remote) -> Option<Reply> {
        use ipc::Remote as R;
        Some(match request {
            R::Open { app, kind } => match self.remote_open(id, app, kind) {
                Ok(session) => Reply::ok(Payload::Value(serde_json::json!({ "session": session }))),
                Err(e) => Reply::error(e),
            },
            R::Input(input) => {
                self.remote_input(id, input);
                return None;
            }
            R::Eis { session } => {
                let Some(owner) = self.hecate.remote.session(session).map(|s| s.id) else {
                    return Some(Reply::error(format!("no remote session {session}")));
                };
                if self.hecate.wm.is_locked() {
                    return Some(Reply::error("the session is locked"));
                }
                // only the process that opened the session hands out its EI connections
                let server = self.hecate.ipc.as_ref()?;
                let (a, b) = (server.peer_pid(owner), server.peer_pid(id));
                if a.is_none() || a != b {
                    return Some(Reply::error("not this connection's remote session"));
                }
                if let Some(c) = self.ipc_client(id) {
                    c.handover = Some(session);
                }
                Reply::unit()
            }
            R::Barriers { barriers } => match self.remote_barriers(id, barriers) {
                Ok(failed) => Reply::ok(Payload::Value(serde_json::json!({ "failed": failed }))),
                Err(e) => Reply::error(e),
            },
            R::Enable | R::Disable => match self.remote_enable(id, matches!(request, R::Enable)) {
                Ok(()) => Reply::unit(),
                Err(e) => Reply::error(e),
            },
            R::Release {
                activation_id,
                cursor,
            } => match self.remote_release(id, activation_id, cursor) {
                Ok(()) => Reply::unit(),
                Err(e) => Reply::error(e),
            },
            R::List => match serde_json::to_value(self.hecate.remote.list()) {
                Ok(v) => Reply::ok(Payload::Value(v)),
                Err(e) => Reply::error(e.to_string()),
            },
        })
    }

    /// `Request::OutputVirtual`: add (or change the mode of), remove and list virtual outputs.
    fn ipc_output_virtual(&mut self, request: ipc::OutputVirtual) -> Reply {
        match request {
            ipc::OutputVirtual::Add {
                name,
                width,
                height,
                refresh_mhz,
            } => match self.virtual_output_add(&name, width, height, refresh_mhz) {
                Ok(output) => Reply::ok(Payload::Output(Some(self.ipc_output(&output)))),
                Err(err) => Reply::error(err),
            },
            ipc::OutputVirtual::Remove { name, if_exists } => {
                if self.virtual_output_remove(&name) || if_exists {
                    Reply::unit()
                } else {
                    Reply::error(format!("no virtual output {name}"))
                }
            }
            ipc::OutputVirtual::List => {
                let outputs = self
                    .hecate
                    .virtual_outputs
                    .iter()
                    .map(|v| (v.output.name(), self.ipc_output(&v.output)))
                    .collect();
                Reply::ok(Payload::Outputs(outputs))
            }
        }
    }

    /// Handle a request without a socket (tests, internal callers).
    pub fn ipc_request(&mut self, req: Request) -> Option<Reply> {
        self.ipc_handle(0, req)
    }

    fn ipc_handle(&mut self, id: u64, req: Request) -> Option<Reply> {
        Some(match req {
            Request::Version => Reply::ok(Payload::Version(ipc::Version {
                compositor: env!("CARGO_PKG_VERSION").into(),
                ipc: ipc::VERSION,
            })),
            Request::Action { action, target } => {
                let action = match serde_json::from_value::<crate::config::action::Action>(action) {
                    Ok(a) => a,
                    Err(err) => return Some(Reply::error(format!("invalid action: {err}"))),
                };
                let window = match &target {
                    None => None,
                    Some(sel) => match self.select_window(sel) {
                        Ok(w) => Some(w),
                        Err(e) => return Some(Reply::error(e)),
                    },
                };
                match action {
                    // The one action that can fail: say why to the caller.
                    crate::config::action::Action::BorderTint(tint) => {
                        if let Err(e) = self.border_tint(&tint, window) {
                            return Some(Reply::error(e));
                        }
                    }
                    action => self.do_action(action, window),
                }
                Reply::unit()
            }
            Request::Outputs => Reply::ok(Payload::Outputs(self.ipc_outputs())),
            Request::FocusedOutput => {
                let o = self.hecate.wm.focused_output.clone();
                Reply::ok(Payload::Output(o.map(|o| self.ipc_output(&o))))
            }
            Request::Workspaces => Reply::ok(Payload::Workspaces(self.ipc_workspaces())),
            Request::Windows => Reply::ok(Payload::Windows(self.ipc_windows())),
            Request::FocusedWindow => {
                let w = self.focused_window();
                Reply::ok(Payload::Window(w.map(|w| self.ipc_window(&w))))
            }
            Request::Window(ipc::Selector::Pick) | Request::Rules(ipc::Selector::Pick) => {
                return self.ipc_start_pick(id, ipc::PickKind::Window);
            }
            Request::Window(sel) | Request::Rules(sel) => match self.select_window(&sel) {
                Ok(w) => Reply::ok(Payload::WindowDetails(Box::new(self.ipc_window_details(&w)))),
                Err(e) => Reply::error(e),
            },
            Request::Tree => Reply::ok(Payload::Tree(self.ipc_tree())),
            Request::Layers => Reply::ok(Payload::Layers(self.ipc_layers())),
            Request::KeyboardLayouts => Reply::ok(Payload::KeyboardLayouts(self.ipc_keyboard_layouts())),
            Request::CursorPosition => {
                let p = self.hecate.pointer_location;
                Reply::ok(Payload::CursorPosition(ipc::CursorPosition {
                    x: p.x,
                    y: p.y,
                    output: self.hecate.wm.output_at(p).map(|o| o.name()),
                }))
            }
            Request::Binds => Reply::ok(Payload::Binds(self.ipc_binds())),
            Request::BindLayers { without } => match self.ipc_bind_layers(without.as_deref()) {
                Ok(layers) => Reply::ok(Payload::BindLayers(layers)),
                Err(e) => Reply::error(e),
            },
            Request::ConfigError => Reply::ok(Payload::ConfigError {
                config_error: self.hecate.last_config_error.clone(),
            }),
            Request::Chord => return self.chord_start(id),
            Request::Config => match serde_json::to_value(&self.hecate.config) {
                Ok(v) => Reply::ok(Payload::Value(v)),
                Err(e) => Reply::error(e.to_string()),
            },
            Request::Reload => {
                let before = self.hecate.config_reload_failures;
                self.reload_config();
                if self.hecate.config_reload_failures > before {
                    Reply::error(self.hecate.last_config_error.clone().unwrap_or_default())
                } else {
                    Reply::unit()
                }
            }
            Request::Validate { path } => match crate::config::load_file(std::path::Path::new(&path)) {
                Ok(_) => Reply::unit(),
                Err(e) => Reply::error(e.to_string()),
            },
            Request::Set { path, value } => match self.set_override(&path, value) {
                Ok(()) => Reply::unit(),
                Err(e) => Reply::error(e),
            },
            Request::Get { path } => match self.get_config_value(&path) {
                Some(v) => Reply::ok(Payload::Value(v)),
                None => Reply::error(format!("no config value at {path:?}")),
            },
            Request::Unset(u) => match self.unset_override(u) {
                Ok(()) => Reply::unit(),
                Err(e) => Reply::error(e),
            },
            Request::Pick(kind) => return self.ipc_start_pick(id, kind),
            Request::Identify { ms } => {
                self.identify_windows(ms);
                Reply::unit()
            }
            Request::Clients => Reply::ok(Payload::Clients(self.ipc_clients())),
            Request::Protocols => {
                let mut globals = crate::state::advertised_globals();
                globals.extend(self.backend.hardware_globals().map(String::from));
                Reply::ok(Payload::Strings(globals))
            }
            Request::Gaming => Reply::ok(Payload::Gaming(self.ipc_gaming())),
            Request::Frames { output } => {
                let stats: Vec<_> = self
                    .hecate
                    .output_state
                    .iter()
                    .filter(|(o, _)| output.as_ref().is_none_or(|n| *n == o.name()))
                    .map(|(o, s)| {
                        let hz = o.current_mode().map(|m| m.refresh as f64 / 1000.0).unwrap_or(0.0);
                        s.frame_stats.ipc(o.name(), hz)
                    })
                    .collect();
                if stats.is_empty() && output.is_some() {
                    Reply::error("no such output")
                } else {
                    Reply::ok(Payload::Frames(stats))
                }
            }
            Request::Blobs(request) => self.ipc_blobs(request),
            Request::OutputVirtual(request) => self.ipc_output_virtual(request),
            Request::LogLevel(level) => match crate::cli::set_log_filter(&level) {
                Ok(filter) => {
                    tracing::info!("log level: {filter} (set HECATE_LOG to start with it)");
                    Reply::unit()
                }
                Err(err) => Reply::error(err),
            },
            Request::EventStream => {
                if let Some(c) = self.ipc_client(id) {
                    c.event_stream = true;
                }
                self.ipc_send(id, &Reply::unit());
                self.ipc_send_full_state(id);
                return None;
            }
            Request::KeyStream => {
                if let Some(c) = self.ipc_client(id) {
                    c.key_stream = true;
                }
                Reply::unit()
            }
            Request::InputActivityStream => {
                if let Some(c) = self.ipc_client(id) {
                    c.activity_stream = true;
                }
                Reply::unit()
            }
            Request::CaptureSessions => Reply::ok(Payload::CaptureSessions(self.capture_sessions())),
            Request::StopCapture { id } => {
                if self.stop_capture(id) {
                    Reply::unit()
                } else {
                    Reply::error(format!("no capture session {id}"))
                }
            }
            Request::HidePointer => {
                self.hide_pointer();
                Reply::unit()
            }
            Request::Shortcuts(request) => self.ipc_shortcuts(id, request),
            Request::Remote(request) => return self.ipc_remote(id, request),
            Request::OutputProfiles(request) => self.ipc_output_profiles(request),
            Request::Mirror {
                output,
                source,
                scaling,
            } => self.ipc_mirror(output, source, scaling),
            Request::LastSession => Reply::ok(Payload::LastSession {
                last_session: self.last_session(),
                autostart: self.hecate.config.autostart.clone(),
            }),
        })
    }

    /// Tint a window's border (the target, else the focused window) until told otherwise
    /// or for `ms`: gold while its Claude session waits for an answer, love when it needs
    /// attention now. Like every border colour change it snaps or fades by
    /// `animations.border`.
    pub fn border_tint(&mut self, tint: &ipc::BorderTint, window: Option<Window>) -> Result<(), String> {
        use crate::render::border;
        let (name, ms) = tint.parts();
        let color = match name {
            "none" => None,
            name => Some(self.hecate.config.border.tint.resolve(name).ok_or_else(|| {
                format!("unknown tint {name:?}: gold, love, foam, none or a #rrggbb colour")
            })?),
        };
        let window = window
            .or_else(|| self.focused_window())
            .ok_or("no window to tint")?;
        let token = border::set_tint(&window, color);
        if let (Some(_), Some(ms)) = (color, ms) {
            let timer = Timer::from_duration(std::time::Duration::from_millis(ms));
            let _ = self.hecate.event_loop.insert_source(timer, move |_, _, state| {
                if border::clear_tint_if(&window, token) {
                    state.hecate.queue_redraw_all();
                }
                TimeoutAction::Drop
            });
        }
        self.hecate.queue_redraw_all();
        Ok(())
    }

    pub(crate) fn ipc_accessibility(&self) -> ipc::Accessibility {
        ipc::Accessibility {
            zoomed: self.hecate.zoom.on,
            zoom_level: self.hecate.zoom.level,
            modifiers: if self.keys_are_private() {
                Default::default()
            } else {
                self.hecate.a11y_keys.stuck_modifiers()
            },
            slow_key_ms: {
                let delay = self.hecate.config.accessibility.slow_keys.delay();
                delay.map_or(0, |d| d.as_millis() as u32)
            },
        }
    }

    fn caps_lock(&self) -> bool {
        let keyboard = self.hecate.seat.get_keyboard();
        keyboard.is_some_and(|k| k.modifier_state().caps_lock)
    }

    fn ipc_send_full_state(&mut self, id: u64) {
        let events = vec![
            Event::OutputsChanged {
                outputs: self.ipc_outputs(),
            },
            Event::WorkspacesChanged {
                workspaces: self.ipc_workspaces(),
            },
            Event::WindowsChanged {
                windows: self.ipc_windows(),
            },
            Event::KeyboardLayoutsChanged {
                keyboard_layouts: self.ipc_keyboard_layouts(),
            },
            Event::LockChanged {
                locked: self.hecate.lock_confirmed(),
            },
            Event::CaptureSessionsChanged {
                sessions: self.capture_sessions(),
            },
            Event::AccessibilityChanged(self.ipc_accessibility()),
            Event::CapsLockChanged { on: self.caps_lock() },
            self.chord_event(),
        ];
        for e in events {
            self.ipc_send(id, &e);
        }
    }

    /// Diff the state against the last snapshot and notify event streams. Called each loop.
    pub fn ipc_refresh(&mut self) {
        self.chord_check();
        let has_streams = self
            .hecate
            .ipc
            .as_ref()
            .is_some_and(|s| s.clients.iter().any(|c| c.event_stream));
        if !has_streams {
            return;
        }
        let windows = self.ipc_windows();
        let workspaces = self.ipc_workspaces();
        let outputs = self.ipc_outputs();
        let layouts = self.ipc_keyboard_layouts();
        let captures = self.capture_sessions();
        let now = Snapshot {
            windows: serde_json::to_string(&windows).unwrap_or_default(),
            workspaces: serde_json::to_string(&workspaces).unwrap_or_default(),
            outputs: serde_json::to_string(&without_clocks(&outputs)).unwrap_or_default(),
            focused_window: self.focused_window().map(|w| crate::wm::WindowExt::wid(&w)),
            focused_output: self.hecate.wm.focused_output.as_ref().map(|o| o.name()),
            layouts: serde_json::to_string(&layouts).unwrap_or_default(),
            locked: self.hecate.lock_confirmed(),
            captures: serde_json::to_string(&captures).unwrap_or_default(),
            accessibility: self.ipc_accessibility(),
            caps_lock: self.caps_lock(),
        };
        let server = self.hecate.ipc.as_mut().unwrap();
        if now == server.last {
            return;
        }
        let mut events = Vec::new();
        if now.outputs != server.last.outputs {
            events.push(Event::OutputsChanged { outputs });
        }
        if now.workspaces != server.last.workspaces {
            events.push(Event::WorkspacesChanged { workspaces });
        }
        if now.windows != server.last.windows {
            events.push(Event::WindowsChanged { windows });
        }
        if now.focused_window != server.last.focused_window {
            events.push(Event::WindowFocusChanged {
                id: now.focused_window,
            });
        }
        if now.focused_output != server.last.focused_output {
            events.push(Event::OutputFocusChanged {
                output: now.focused_output.clone(),
            });
        }
        if now.layouts != server.last.layouts {
            events.push(Event::KeyboardLayoutSwitched {
                idx: layouts.current_idx,
            });
        }
        if now.locked != server.last.locked {
            events.push(Event::LockChanged { locked: now.locked });
        }
        if now.captures != server.last.captures {
            events.push(Event::CaptureSessionsChanged { sessions: captures });
        }
        if now.accessibility != server.last.accessibility {
            events.push(Event::AccessibilityChanged(now.accessibility.clone()));
        }
        if now.caps_lock != server.last.caps_lock {
            events.push(Event::CapsLockChanged { on: now.caps_lock });
        }
        server.last = now;
        let ids: Vec<u64> = server
            .clients
            .iter()
            .filter(|c| c.event_stream)
            .map(|c| c.id)
            .collect();
        for id in ids {
            for e in &events {
                self.ipc_send(id, e);
            }
        }
    }

    pub fn ipc_broadcast_event(&mut self, event: Event) {
        let Some(server) = self.hecate.ipc.as_ref() else {
            return;
        };
        let ids: Vec<u64> = server
            .clients
            .iter()
            .filter(|c| c.event_stream)
            .map(|c| c.id)
            .collect();
        for id in ids {
            self.ipc_send(id, &event);
        }
    }

    /// Send an `InputActivity` event to the connections that asked for them.
    pub fn ipc_broadcast_activity(&mut self, event: Event) {
        let Some(server) = self.hecate.ipc.as_ref() else {
            return;
        };
        let ids: Vec<u64> = server
            .clients
            .iter()
            .filter(|c| c.activity_stream)
            .map(|c| c.id)
            .collect();
        for id in ids {
            self.ipc_send(id, &event);
        }
    }

    /// Whether anyone listens to the keys (`hecate msg keys`).
    pub fn ipc_has_key_stream(&self) -> bool {
        self.hecate
            .ipc
            .as_ref()
            .is_some_and(|s| s.clients.iter().any(|c| c.key_stream))
    }

    pub fn ipc_broadcast_key(&mut self, event: ipc::KeyEvent) {
        let Some(server) = self.hecate.ipc.as_ref() else {
            return;
        };
        let ids: Vec<u64> = server
            .clients
            .iter()
            .filter(|c| c.key_stream)
            .map(|c| c.id)
            .collect();
        for id in ids {
            self.ipc_send(id, &event);
        }
    }

    fn ipc_start_pick(&mut self, id: u64, kind: ipc::PickKind) -> Option<Reply> {
        if let Some(c) = self.ipc_client(id) {
            c.pending_pick = Some(kind);
        }
        self.hecate.cursor_status =
            smithay::input::pointer::CursorImageStatus::Named(smithay::input::pointer::CursorIcon::Crosshair);
        self.hecate.queue_redraw_all();
        None
    }

    pub fn has_pending_pick(&self) -> bool {
        self.hecate
            .ipc
            .as_ref()
            .is_some_and(|s| s.clients.iter().any(|c| c.pending_pick.is_some()))
    }

    /// Answer pending picks with what's at the pointer (or cancel).
    pub fn finish_picks(&mut self, cancelled: bool) {
        let Some(server) = self.hecate.ipc.as_mut() else {
            return;
        };
        let pending: Vec<(u64, ipc::PickKind)> = server
            .clients
            .iter_mut()
            .filter_map(|c| c.pending_pick.take().map(|k| (c.id, k)))
            .collect();
        self.hecate.cursor_status = smithay::input::pointer::CursorImageStatus::default_named();
        let pos = self.hecate.pointer_location;
        for (id, kind) in pending {
            let picked = if cancelled {
                ipc::Picked::Cancelled
            } else {
                self.pick_at(kind, pos)
            };
            self.ipc_send(id, &Reply::ok(Payload::Picked(picked)));
        }
    }

    fn pick_at(
        &mut self,
        kind: ipc::PickKind,
        pos: smithay::utils::Point<f64, smithay::utils::Logical>,
    ) -> ipc::Picked {
        let output = self.hecate.wm.output_at(pos).map(|o| o.name());
        match kind {
            ipc::PickKind::Window => {
                let under = self.contents_under(pos);
                match under.window {
                    Some(w) => ipc::Picked::Window(Box::new(self.ipc_window_details(&w))),
                    None => ipc::Picked::Cancelled,
                }
            }
            ipc::PickKind::Layer => {
                let layers = self.ipc_layers();
                layers
                    .into_iter()
                    .rev()
                    .find(|l| {
                        let g = l.geometry;
                        pos.x >= g.x as f64
                            && pos.y >= g.y as f64
                            && pos.x < (g.x + g.width) as f64
                            && pos.y < (g.y + g.height) as f64
                    })
                    .map(ipc::Picked::Layer)
                    .unwrap_or(ipc::Picked::Cancelled)
            }
            ipc::PickKind::Output => output.map(ipc::Picked::Output).unwrap_or(ipc::Picked::Cancelled),
            ipc::PickKind::Point => ipc::Picked::Point {
                x: pos.x,
                y: pos.y,
                output,
            },
            ipc::PickKind::Color => match self.pixel_at(pos) {
                Some(hex) => ipc::Picked::Color { hex },
                None => ipc::Picked::Cancelled,
            },
        }
    }
}

/// Outputs with a virtual output's ages zeroed: they change every millisecond, which is not a
/// change worth an `OutputsChanged` event.
fn without_clocks(
    outputs: &std::collections::BTreeMap<String, ipc::Output>,
) -> std::collections::BTreeMap<String, ipc::Output> {
    let mut outputs = outputs.clone();
    for o in outputs.values_mut() {
        if let Some(v) = o.virtual_info.as_mut() {
            v.age_ms = 0;
            v.captured_ms_ago = v.captured_ms_ago.map(|_| 0);
        }
    }
    outputs
}

#[cfg(test)]
mod tests {
    use crate::config::action::Action;
    use hecate_ipc::{BorderTint, TimedTint};
    use serde_json::json;

    #[test]
    fn border_tint_forms() {
        let parse = |v| serde_json::from_value::<Action>(v).map_err(|e| e.to_string());
        assert_eq!(
            parse(json!({"border_tint": "gold"})),
            Ok(Action::BorderTint(BorderTint::Color("gold".into())))
        );
        let timed = TimedTint {
            color: "#ff0000".into(),
            ms: Some(3000),
        };
        assert_eq!(
            parse(json!({"border_tint": {"color": "#ff0000", "ms": 3000}})),
            Ok(Action::BorderTint(BorderTint::Timed(timed)))
        );
        let err = parse(json!({"border_tint": {"colour": "gold"}})).unwrap_err();
        assert!(
            err.contains("border_tint takes a colour name or { color, ms }"),
            "{err}"
        );
        assert!(parse(json!({"border_tint": 3})).is_err());
        // Other actions are still themselves.
        assert_eq!(parse(json!("close")), Ok(Action::Close));
        assert!(matches!(parse(json!({"workspace": 3})), Ok(Action::Workspace(_))));
    }
}
