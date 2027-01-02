//! Wayland test client.
//!
//! Adapted from niri's test client (https://github.com/YaLTeR/niri, GPL-3.0-or-later).

use std::cmp::min;
use std::collections::HashMap;
use std::fmt;
use std::fmt::Write as _;
use std::os::unix::net::UnixStream;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use calloop::EventLoop;
use calloop_wayland_source::WaylandSource;
use single_pixel_buffer::v1::client::wp_single_pixel_buffer_manager_v1::WpSinglePixelBufferManagerV1;
use smithay::reexports::wayland_protocols::wp::keyboard_shortcuts_inhibit::zv1::client::zwp_keyboard_shortcuts_inhibit_manager_v1::ZwpKeyboardShortcutsInhibitManagerV1;
use smithay::reexports::wayland_protocols::wp::pointer_constraints::zv1::client::zwp_locked_pointer_v1::{self, ZwpLockedPointerV1};
use smithay::reexports::wayland_protocols::wp::pointer_constraints::zv1::client::zwp_pointer_constraints_v1::{self, ZwpPointerConstraintsV1};
use smithay::reexports::wayland_protocols::wp::keyboard_shortcuts_inhibit::zv1::client::zwp_keyboard_shortcuts_inhibitor_v1::{self, ZwpKeyboardShortcutsInhibitorV1};
use smithay::reexports::wayland_protocols::wp::commit_timing::v1::client::wp_commit_timer_v1::WpCommitTimerV1;
use smithay::reexports::wayland_protocols::wp::commit_timing::v1::client::wp_commit_timing_manager_v1::WpCommitTimingManagerV1;
use smithay::reexports::wayland_protocols::wp::content_type::v1::client::wp_content_type_manager_v1::WpContentTypeManagerV1;
use smithay::reexports::wayland_protocols::wp::fifo::v1::client::wp_fifo_manager_v1::WpFifoManagerV1;
use smithay::reexports::wayland_protocols::wp::fifo::v1::client::wp_fifo_v1::WpFifoV1;
use smithay::reexports::wayland_protocols::wp::content_type::v1::client::wp_content_type_v1::WpContentTypeV1;
use smithay::reexports::wayland_protocols::wp::single_pixel_buffer;
use smithay::reexports::wayland_protocols::ext::session_lock::v1::client::ext_session_lock_manager_v1::ExtSessionLockManagerV1;
use smithay::reexports::wayland_protocols::ext::session_lock::v1::client::ext_session_lock_surface_v1::{
    self, ExtSessionLockSurfaceV1,
};
use smithay::reexports::wayland_protocols::ext::session_lock::v1::client::ext_session_lock_v1::{
    self, ExtSessionLockV1,
};
use smithay::reexports::wayland_protocols::ext::background_effect::v1::client::ext_background_effect_manager_v1::{
    self, ExtBackgroundEffectManagerV1,
};
use smithay::reexports::wayland_protocols::ext::background_effect::v1::client::ext_background_effect_surface_v1::ExtBackgroundEffectSurfaceV1;
use smithay::reexports::wayland_protocols::wp::tearing_control::v1::client::wp_tearing_control_manager_v1::WpTearingControlManagerV1;
use smithay::reexports::wayland_protocols::wp::tearing_control::v1::client::wp_tearing_control_v1::WpTearingControlV1;
use smithay::reexports::wayland_protocols::wp::pointer_warp::v1::client::wp_pointer_warp_v1::WpPointerWarpV1;
use smithay::reexports::wayland_protocols::wp::alpha_modifier::v1::client::wp_alpha_modifier_v1::WpAlphaModifierV1;
use smithay::reexports::wayland_protocols::wp::alpha_modifier::v1::client::wp_alpha_modifier_surface_v1::WpAlphaModifierSurfaceV1;
use smithay::reexports::wayland_protocols::xdg::toplevel_icon::v1::client::xdg_toplevel_icon_manager_v1::{self, XdgToplevelIconManagerV1};
use smithay::reexports::wayland_protocols::xdg::toplevel_icon::v1::client::xdg_toplevel_icon_v1::XdgToplevelIconV1;
use smithay::reexports::wayland_protocols::xdg::toplevel_tag::v1::client::xdg_toplevel_tag_manager_v1::XdgToplevelTagManagerV1;
use smithay::reexports::wayland_protocols::xdg::dialog::v1::client::xdg_wm_dialog_v1::XdgWmDialogV1;
use smithay::reexports::wayland_protocols::xdg::dialog::v1::client::xdg_dialog_v1::XdgDialogV1;
use smithay::reexports::wayland_protocols::xdg::system_bell::v1::client::xdg_system_bell_v1::XdgSystemBellV1;
use smithay::reexports::wayland_protocols::wp::text_input::zv3::client::zwp_text_input_manager_v3::ZwpTextInputManagerV3;
use smithay::reexports::wayland_protocols::wp::text_input::zv3::client::zwp_text_input_v3::ZwpTextInputV3;
use smithay::reexports::wayland_protocols::wp::viewporter::client::wp_viewport::WpViewport;
use smithay::reexports::wayland_protocols::wp::viewporter::client::wp_viewporter::WpViewporter;
use smithay::reexports::wayland_protocols::xdg::decoration::zv1::client::zxdg_decoration_manager_v1::ZxdgDecorationManagerV1;
use smithay::reexports::wayland_protocols::xdg::decoration::zv1::client::zxdg_toplevel_decoration_v1::{self, ZxdgToplevelDecorationV1};
use smithay::reexports::wayland_protocols::xdg::shell::client::xdg_popup::{self, XdgPopup};
use smithay::reexports::wayland_protocols::xdg::shell::client::xdg_positioner::XdgPositioner;
use smithay::reexports::wayland_protocols::xdg::shell::client::xdg_surface::{self, XdgSurface};
use smithay::reexports::wayland_protocols::xdg::shell::client::xdg_toplevel::{self, XdgToplevel};
use smithay::reexports::wayland_protocols::xdg::shell::client::xdg_wm_base::{self, XdgWmBase};
use smithay::reexports::wayland_protocols_wlr::layer_shell::v1::client::zwlr_layer_shell_v1::{
    self, ZwlrLayerShellV1,
};
use smithay::reexports::wayland_protocols_wlr::layer_shell::v1::client::zwlr_layer_surface_v1::{
    self, ZwlrLayerSurfaceV1,
};
use smithay::reexports::wayland_protocols::ext::foreign_toplevel_list::v1::client::ext_foreign_toplevel_handle_v1::{self, ExtForeignToplevelHandleV1};
use smithay::reexports::wayland_protocols::ext::foreign_toplevel_list::v1::client::ext_foreign_toplevel_list_v1::{self, ExtForeignToplevelListV1};
use crate::protocols::focus_grab::client::hyprland_focus_grab_manager_v1::HyprlandFocusGrabManagerV1;
use crate::protocols::focus_grab::client::hyprland_focus_grab_v1::{self, HyprlandFocusGrabV1};
use crate::protocols::session_management::client::xdg_session_manager_v1::XdgSessionManagerV1;
use crate::protocols::session_management::client::xdg_session_v1::{self, XdgSessionV1};
use crate::protocols::session_management::client::xdg_toplevel_session_v1::{self, XdgToplevelSessionV1};
use smithay::reexports::wayland_protocols::ext::image_capture_source::v1::client::ext_foreign_toplevel_image_capture_source_manager_v1::ExtForeignToplevelImageCaptureSourceManagerV1;
use smithay::reexports::wayland_protocols::ext::image_capture_source::v1::client::ext_image_capture_source_v1::ExtImageCaptureSourceV1;
use smithay::reexports::wayland_protocols::ext::image_capture_source::v1::client::ext_output_image_capture_source_manager_v1::ExtOutputImageCaptureSourceManagerV1;
use smithay::reexports::wayland_protocols::ext::image_copy_capture::v1::client::ext_image_copy_capture_cursor_session_v1::{self, ExtImageCopyCaptureCursorSessionV1};
use smithay::reexports::wayland_protocols::ext::image_copy_capture::v1::client::ext_image_copy_capture_frame_v1::{self, ExtImageCopyCaptureFrameV1};
use smithay::reexports::wayland_protocols::ext::image_copy_capture::v1::client::ext_image_copy_capture_manager_v1::{self, ExtImageCopyCaptureManagerV1};
use smithay::reexports::wayland_protocols::ext::image_copy_capture::v1::client::ext_image_copy_capture_session_v1::{self, ExtImageCopyCaptureSessionV1};
use smithay::reexports::wayland_protocols::ext::workspace::v1::client::ext_workspace_group_handle_v1::{self, ExtWorkspaceGroupHandleV1};
use smithay::reexports::wayland_protocols::ext::workspace::v1::client::ext_workspace_handle_v1::{self, ExtWorkspaceHandleV1};
use smithay::reexports::wayland_protocols::ext::workspace::v1::client::ext_workspace_manager_v1::{self, ExtWorkspaceManagerV1};
use smithay::reexports::wayland_protocols_wlr::foreign_toplevel::v1::client::zwlr_foreign_toplevel_handle_v1::{self, ZwlrForeignToplevelHandleV1};
use smithay::reexports::wayland_protocols_wlr::foreign_toplevel::v1::client::zwlr_foreign_toplevel_manager_v1::{self, ZwlrForeignToplevelManagerV1};
use smithay::reexports::wayland_protocols_wlr::gamma_control::v1::client::zwlr_gamma_control_manager_v1::ZwlrGammaControlManagerV1;
use smithay::reexports::wayland_protocols_wlr::output_power_management::v1::client::zwlr_output_power_manager_v1::ZwlrOutputPowerManagerV1;
use smithay::reexports::wayland_protocols_wlr::screencopy::v1::client::zwlr_screencopy_frame_v1::{self, ZwlrScreencopyFrameV1};
use smithay::reexports::wayland_protocols_wlr::screencopy::v1::client::zwlr_screencopy_manager_v1::ZwlrScreencopyManagerV1;
use smithay::reexports::wayland_protocols_wlr::output_power_management::v1::client::zwlr_output_power_v1::{self, ZwlrOutputPowerV1};
use smithay::reexports::wayland_protocols_wlr::output_management::v1::client::zwlr_output_configuration_head_v1::ZwlrOutputConfigurationHeadV1;
use smithay::reexports::wayland_protocols_wlr::output_management::v1::client::zwlr_output_configuration_v1::{self, ZwlrOutputConfigurationV1};
use smithay::reexports::wayland_protocols_wlr::output_management::v1::client::zwlr_output_head_v1::{self, ZwlrOutputHeadV1};
use smithay::reexports::wayland_protocols_wlr::output_management::v1::client::zwlr_output_manager_v1::{self, ZwlrOutputManagerV1};
use smithay::reexports::wayland_protocols_wlr::output_management::v1::client::zwlr_output_mode_v1::{self, ZwlrOutputModeV1};
use smithay::reexports::wayland_protocols_wlr::gamma_control::v1::client::zwlr_gamma_control_v1::{self, ZwlrGammaControlV1};
use smithay::reexports::wayland_protocols_wlr::virtual_pointer::v1::client::zwlr_virtual_pointer_manager_v1::ZwlrVirtualPointerManagerV1;
use smithay::reexports::wayland_protocols_wlr::virtual_pointer::v1::client::zwlr_virtual_pointer_v1::ZwlrVirtualPointerV1;
use wayland_backend::client::Backend;
use wayland_client::globals::Global;
use wayland_client::protocol::wl_buffer::{self, WlBuffer};
use wayland_client::protocol::wl_callback::{self, WlCallback};
use wayland_client::protocol::wl_compositor::WlCompositor;
use wayland_client::protocol::wl_data_device::{self, WlDataDevice};
use wayland_client::protocol::wl_data_device_manager::WlDataDeviceManager;
use wayland_client::protocol::wl_data_offer::WlDataOffer;
use wayland_client::protocol::wl_data_source::{self, WlDataSource};
use wayland_client::protocol::wl_display::WlDisplay;
use wayland_client::protocol::wl_fixes::WlFixes;
use wayland_client::protocol::wl_keyboard::{self, WlKeyboard};
use wayland_client::protocol::wl_output::{self, WlOutput};
use wayland_client::protocol::wl_pointer::{self, WlPointer};
use wayland_client::protocol::wl_registry::{self, WlRegistry};
use wayland_client::protocol::wl_seat::{self, WlSeat};
use wayland_client::protocol::wl_shm::{self, WlShm};
use wayland_client::protocol::wl_shm_pool::WlShmPool;
use wayland_client::protocol::wl_subcompositor::WlSubcompositor;
use wayland_client::protocol::wl_subsurface::WlSubsurface;
use wayland_client::protocol::wl_surface::{self, WlSurface};
use wayland_client::protocol::wl_touch::{self, WlTouch};
use wayland_client::{Connection, Dispatch, Proxy as _, QueueHandle};
use wayland_protocols_misc::zwp_input_method_v2::client::zwp_input_method_keyboard_grab_v2::{
    self, ZwpInputMethodKeyboardGrabV2,
};
use wayland_protocols_misc::zwp_input_method_v2::client::zwp_input_method_manager_v2::ZwpInputMethodManagerV2;
use wayland_protocols_misc::zwp_input_method_v2::client::zwp_input_method_v2::ZwpInputMethodV2;
use wayland_protocols_misc::zwp_input_method_v2::client::zwp_input_popup_surface_v2::ZwpInputPopupSurfaceV2;

pub struct Client {
    pub id: ClientId,
    pub event_loop: EventLoop<'static, State>,
    pub connection: Connection,
    pub qh: QueueHandle<State>,
    pub display: WlDisplay,
    pub state: State,
}

pub struct State {
    pub qh: QueueHandle<State>,

    pub globals: Vec<Global>,
    pub registry: Option<WlRegistry>,
    /// Every wl_pointer event of the seat's pointer, in order.
    pub pointer_events: Vec<wl_pointer::Event>,
    /// The serial of the last key event and of the last wl_touch.down.
    pub key_serial: Option<u32>,
    pub touch_serial: Option<u32>,
    /// The viewports `fill_surface` made.
    pub bare_viewports: Vec<(WlSurface, WpViewport)>,
    /// Drags of ours the compositor cancelled.
    pub drags_cancelled: usize,
    /// Sizes the toplevel icon manager asked for.
    pub icon_sizes: Vec<i32>,
    pub outputs: HashMap<WlOutput, String>,
    pub surfaces: HashMap<WlSurface, Surface>,
    pub seats: HashMap<WlSeat, Seat>,

    pub compositor: Option<WlCompositor>,
    pub shm: Option<WlShm>,
    pub decoration_manager: Option<ZxdgDecorationManagerV1>,
    /// Last decoration mode received per toplevel decoration object.
    pub decoration_modes: HashMap<ZxdgToplevelDecorationV1, zxdg_toplevel_decoration_v1::Mode>,
    pub xdg_wm_base: Option<XdgWmBase>,
    pub layer_shell: Option<ZwlrLayerShellV1>,
    pub virtual_pointer_manager: Option<ZwlrVirtualPointerManagerV1>,
    pub spbm: Option<WpSinglePixelBufferManagerV1>,
    pub viewporter: Option<WpViewporter>,
    pub ksim: Option<ZwpKeyboardShortcutsInhibitManagerV1>,
    pub wlr_toplevel_manager: Option<ZwlrForeignToplevelManagerV1>,
    pub ext_toplevel_list: Option<ExtForeignToplevelListV1>,
    /// Toplevels announced over wlr-foreign-toplevel-management, in announcement order.
    pub wlr_toplevels: Vec<(ZwlrForeignToplevelHandleV1, ForeignToplevel)>,
    /// Toplevels announced over ext-foreign-toplevel-list, in announcement order.
    pub ext_toplevels: Vec<(ExtForeignToplevelHandleV1, ForeignToplevel)>,
    pub workspace_manager: Option<ExtWorkspaceManagerV1>,
    pub ws_groups: Vec<(ExtWorkspaceGroupHandleV1, WsGroup)>,
    pub ws_handles: Vec<(ExtWorkspaceHandleV1, WsHandle)>,
    pub ws_done_count: usize,
    pub gamma_manager: Option<ZwlrGammaControlManagerV1>,
    pub output_manager: Option<ZwlrOutputManagerV1>,
    pub power_manager: Option<ZwlrOutputPowerManagerV1>,
    pub screencopy_manager: Option<ZwlrScreencopyManagerV1>,
    pub focus_grab_manager: Option<HyprlandFocusGrabManagerV1>,
    pub tearing_manager: Option<WpTearingControlManagerV1>,
    pub background_effect_manager: Option<ExtBackgroundEffectManagerV1>,
    /// Last `capabilities` from the background effect manager.
    pub background_effect_caps: Option<u32>,
    pub fifo_manager: Option<WpFifoManagerV1>,
    pub commit_timing_manager: Option<WpCommitTimingManagerV1>,
    pub content_type_manager: Option<WpContentTypeManagerV1>,
    pub pointer_constraints: Option<ZwpPointerConstraintsV1>,
    /// Per locked pointer: `locked` (true) and `unlocked` (false) events, in order.
    pub locked_pointers: Vec<(ZwpLockedPointerV1, Vec<bool>)>,
    /// Grabs that received `cleared`, once per event.
    pub focus_grabs_cleared: Vec<HyprlandFocusGrabV1>,
    /// Keys an input method's keyboard grab was sent.
    pub input_method_keys: usize,
    pub session_events: Vec<(XdgSessionV1, xdg_session_v1::Event)>,
    /// Restored windows, and how many configures there were in all before that.
    pub toplevels_restored: Vec<(XdgToplevelSessionV1, usize)>,
    pub output_source_manager: Option<ExtOutputImageCaptureSourceManagerV1>,
    pub toplevel_source_manager: Option<ExtForeignToplevelImageCaptureSourceManagerV1>,
    pub copy_capture_manager: Option<ExtImageCopyCaptureManagerV1>,
    pub capture_sessions: Vec<(ExtImageCopyCaptureSessionV1, CaptureSession)>,
    pub capture_frames: Vec<(ExtImageCopyCaptureFrameV1, CopyFrame)>,
    pub cursor_sessions: Vec<(ExtImageCopyCaptureCursorSessionV1, CursorSessionEvents)>,
    pub screencopy_frames: Vec<(ZwlrScreencopyFrameV1, CopyFrame)>,
    /// Per power control: modes received in order, and whether it failed.
    pub power_controls: Vec<(ZwlrOutputPowerV1, Vec<zwlr_output_power_v1::Mode>, bool)>,
    pub output_serial: Option<u32>,
    pub heads: Vec<(ZwlrOutputHeadV1, Head)>,
    pub head_modes: HashMap<ZwlrOutputModeV1, HeadMode>,
    pub output_confs: HashMap<ZwlrOutputConfigurationV1, ConfResult>,
    /// Per gamma control: received size and whether it failed.
    pub gamma_controls: Vec<(ZwlrGammaControlV1, Option<u32>, bool)>,

    pub windows: Vec<Window>,
    pub popups: Vec<Popup>,
    pub layers: Vec<LayerSurface>,

    pub session_lock_manager: Option<ExtSessionLockManagerV1>,
    pub session_lock: Option<ExtSessionLockV1>,
    pub session_locked: bool,
    /// Lock surfaces with the output they were made for.
    pub lock_surfaces: Vec<(ExtSessionLockSurfaceV1, WlSurface, WlOutput)>,
}

pub struct Window {
    pub qh: QueueHandle<State>,
    pub spbm: WpSinglePixelBufferManagerV1,
    pub shm: WlShm,

    pub surface: WlSurface,
    pub xdg_surface: XdgSurface,
    pub xdg_toplevel: XdgToplevel,
    pub viewport: WpViewport,
    pub pending_configure: Configure,
    pub configures_received: Vec<(u32, Configure)>,
    pub close_requested: bool,
    pub last_acked: Option<u32>,

    pub configures_looked_at: usize,
}

/// An xdg_popup on a window.
pub struct Popup {
    pub surface: WlSurface,
    pub xdg_surface: XdgSurface,
    pub xdg_popup: XdgPopup,
    pub configures_received: Vec<u32>,
    /// `popup_done` arrived: the compositor dismissed it.
    pub done: bool,
}

pub struct LayerSurface {
    pub qh: QueueHandle<State>,
    pub spbm: WpSinglePixelBufferManagerV1,
    pub shm: WlShm,

    pub surface: WlSurface,
    pub layer_surface: ZwlrLayerSurfaceV1,
    pub viewport: WpViewport,
    pub configures_received: Vec<(u32, LayerConfigure)>,
    pub close_requested: bool,

    pub configures_looked_at: usize,
}

/// Committed (after `done`) and pending state of a foreign toplevel handle.
#[derive(Debug, Default, Clone)]
pub struct ForeignToplevel {
    pub identifier: String,
    pub title: String,
    pub app_id: String,
    pub states: Vec<u32>,
    pub outputs: usize,
    pub closed: bool,
    pub done_count: usize,
    pending: Option<Box<ForeignToplevel>>,
}

impl ForeignToplevel {
    fn pending(&mut self) -> &mut ForeignToplevel {
        if self.pending.is_none() {
            let mut p = self.clone();
            p.pending = None;
            self.pending = Some(Box::new(p));
        }
        self.pending.as_mut().unwrap()
    }

    fn done(&mut self) {
        if let Some(p) = self.pending.take() {
            let done_count = self.done_count;
            *self = *p;
            self.done_count = done_count;
        }
        self.done_count += 1;
    }

    pub fn activated(&self) -> bool {
        self.states
            .contains(&(zwlr_foreign_toplevel_handle_v1::State::Activated as u32))
    }

    pub fn has_state(&self, st: zwlr_foreign_toplevel_handle_v1::State) -> bool {
        self.states.contains(&(st as u32))
    }
}

/// Events received for a screencopy frame.
#[derive(Debug, Default, Clone)]
pub struct CopyFrame {
    /// (format, width, height, stride) of the shm buffer the compositor wants.
    pub shm: Option<(u32, u32, u32, u32)>,
    pub buffer_done: bool,
    pub damage: Vec<(u32, u32, u32, u32)>,
    pub ready: bool,
    pub failed: bool,
}

/// Events received on an ext-image-copy-capture session.
#[derive(Debug, Default, Clone)]
pub struct CaptureSession {
    pub buffer_size: Option<(u32, u32)>,
    pub shm_formats: Vec<u32>,
    pub done: usize,
    pub stopped: bool,
}

/// Events received on an ext-image-copy-capture cursor session.
#[derive(Debug, Default, Clone, PartialEq)]
pub struct CursorSessionEvents {
    pub entered: usize,
    pub left: usize,
    pub position: Option<(i32, i32)>,
    pub hotspot: Option<(i32, i32)>,
}

/// A client-side shm buffer we can read back.
pub struct CaptureBuffer {
    pub buffer: WlBuffer,
    file: std::fs::File,
    pub width: i32,
    pub height: i32,
    stride: i32,
}

impl CaptureBuffer {
    /// RGB at (x, y) of an XRGB8888 buffer.
    pub fn new(shm: &WlShm, qh: &QueueHandle<State>, w: i32, h: i32) -> Self {
        Self::with_format(shm, qh, w, h, wl_shm::Format::Xrgb8888)
    }

    pub fn with_format(shm: &WlShm, qh: &QueueHandle<State>, w: i32, h: i32, format: wl_shm::Format) -> Self {
        use std::os::fd::{AsFd, FromRawFd, OwnedFd};
        let stride = w * 4;
        let size = stride * h;
        // SAFETY: memfd_create with a valid NUL-terminated name.
        let fd = unsafe { libc::memfd_create(c"hecate-capture".as_ptr(), libc::MFD_CLOEXEC) };
        assert!(fd >= 0, "memfd_create failed");
        // SAFETY: fd is a fresh, owned descriptor.
        let file = std::fs::File::from(unsafe { OwnedFd::from_raw_fd(fd) });
        file.set_len(size as u64).unwrap();
        let pool: WlShmPool = shm.create_pool(file.as_fd(), size, qh, ());
        let buffer = pool.create_buffer(0, w, h, stride, format, qh, ());
        pool.destroy();
        CaptureBuffer {
            buffer,
            file,
            width: w,
            height: h,
            stride,
        }
    }

    pub fn rgb(&self, x: i32, y: i32) -> [u8; 3] {
        use std::os::unix::fs::FileExt;
        let mut px = [0u8; 4];
        self.file
            .read_exact_at(&mut px, (y * self.stride + x * 4) as u64)
            .unwrap();
        // Little-endian B, G, R, X.
        [px[2], px[1], px[0]]
    }

    /// Paint a rectangle of an XRGB8888 buffer, as a client reusing it would.
    pub fn fill(&self, x: i32, y: i32, w: i32, h: i32, rgb: [u8; 3]) {
        use std::os::unix::fs::FileExt;
        let px = [rgb[2], rgb[1], rgb[0], 255];
        let row: Vec<u8> = px.iter().copied().cycle().take(w as usize * 4).collect();
        for yy in y..y + h {
            self.file
                .write_all_at(&row, (yy * self.stride + x * 4) as u64)
                .unwrap();
        }
    }

    /// RGBA at (x, y) of an ARGB8888 buffer.
    pub fn rgba(&self, x: i32, y: i32) -> [u8; 4] {
        use std::os::unix::fs::FileExt;
        let mut px = [0u8; 4];
        self.file
            .read_exact_at(&mut px, (y * self.stride + x * 4) as u64)
            .unwrap();
        [px[2], px[1], px[0], px[3]]
    }
}

#[derive(Debug, Default, Clone)]
pub struct Head {
    pub name: String,
    pub enabled: bool,
    pub modes: Vec<ZwlrOutputModeV1>,
    pub current_mode: Option<ZwlrOutputModeV1>,
    pub position: (i32, i32),
    pub scale: f64,
    pub transform: i32,
    pub adaptive_sync: bool,
    pub finished: bool,
}

#[derive(Debug, Default, Clone, Copy, PartialEq)]
pub struct HeadMode {
    pub size: (i32, i32),
    pub refresh: i32,
    pub preferred: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConfResult {
    Pending,
    Succeeded,
    Failed,
    Cancelled,
}

#[derive(Debug, Default, Clone)]
pub struct WsGroup {
    pub outputs: Vec<WlOutput>,
    pub workspaces: Vec<ExtWorkspaceHandleV1>,
    pub removed: bool,
}

#[derive(Debug, Default, Clone)]
pub struct WsHandle {
    pub id: Option<String>,
    pub name: String,
    pub coordinates: Vec<u32>,
    pub state: u32,
    pub capabilities: u32,
    pub removed: bool,
}

impl WsHandle {
    pub fn active(&self) -> bool {
        self.state & ext_workspace_handle_v1::State::Active.bits() != 0
    }

    pub fn urgent(&self) -> bool {
        self.state & ext_workspace_handle_v1::State::Urgent.bits() != 0
    }
}

#[derive(Debug, Default)]
pub struct Seat {
    pub keyboard: Option<Keyboard>,
    pub touch: Option<WlTouch>,
    pub pointer: Option<WlPointer>,
    /// wl_touch events, in order.
    pub touch_events: Vec<TouchEvent>,
}

#[derive(Debug, Clone, PartialEq)]
pub enum TouchEvent {
    Down {
        surface: WlSurface,
        id: i32,
        x: f64,
        y: f64,
    },
    Motion {
        id: i32,
        x: f64,
        y: f64,
    },
    Up {
        id: i32,
    },
    Frame,
    Cancel,
}

#[derive(Debug)]
pub struct Surface {
    pub keyboard_events_received: Vec<KeyboardEvent>,
    pub keyboard_events_looked_at: usize,
}

#[derive(Debug)]
pub struct Keyboard {
    pub proxy: WlKeyboard,
    pub surface: Option<WlSurface>,
}

#[derive(Debug, Clone)]
pub enum KeyboardEvent {
    Enter {
        keys: Vec<u8>,
    },
    Leave,
    Key {
        key: u32,
        state: wl_keyboard::KeyState,
    },
    Modifiers {
        depressed: u32,
        latched: u32,
        locked: u32,
        group: u32,
    },
}

#[derive(Debug, Clone, Default)]
pub struct Configure {
    pub size: (i32, i32),
    pub bounds: Option<(i32, i32)>,
    pub states: Vec<xdg_toplevel::State>,
}

#[derive(Debug, Clone, Copy)]
pub struct LayerConfigure {
    pub size: (u32, u32),
}

#[derive(Clone, Copy, Default)]
pub struct LayerMargin {
    pub top: i32,
    pub right: i32,
    pub bottom: i32,
    pub left: i32,
}

#[derive(Clone, Copy, Default)]
pub struct LayerConfigureProps {
    pub size: Option<(u32, u32)>,
    pub anchor: Option<zwlr_layer_surface_v1::Anchor>,
    pub exclusive_zone: Option<i32>,
    pub margin: Option<LayerMargin>,
    pub kb_interactivity: Option<zwlr_layer_surface_v1::KeyboardInteractivity>,
    pub layer: Option<zwlr_layer_shell_v1::Layer>,
    pub exclusive_edge: Option<zwlr_layer_surface_v1::Anchor>,
}

#[derive(Default)]
pub struct SyncData {
    pub done: AtomicBool,
}

static CLIENT_ID_COUNTER: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct ClientId(u64);

impl ClientId {
    fn next() -> ClientId {
        ClientId(CLIENT_ID_COUNTER.fetch_add(1, Ordering::Relaxed))
    }
}

impl fmt::Display for KeyboardEvent {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            KeyboardEvent::Enter { keys } => {
                write!(f, "enter: {keys:?}")?;
            }
            KeyboardEvent::Leave => {
                write!(f, "leave")?;
            }
            KeyboardEvent::Key { key, state } => {
                let action = match state {
                    wl_keyboard::KeyState::Released => "released",
                    wl_keyboard::KeyState::Pressed => "pressed",
                    wl_keyboard::KeyState::Repeated => "repeated",
                    _ => unreachable!(),
                };
                write!(f, "key {action}: {key}")?;
            }
            KeyboardEvent::Modifiers {
                depressed,
                latched,
                locked,
                group,
            } => {
                write!(
                    f,
                    "modifiers: depressed={depressed}, latched={latched}, \
                     locked={locked}, group={group}"
                )?;
            }
        }
        Ok(())
    }
}

impl fmt::Display for Configure {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "size: {} × {}, ", self.size.0, self.size.1)?;
        if let Some(bounds) = self.bounds {
            write!(f, "bounds: {} × {}, ", bounds.0, bounds.1)?;
        } else {
            write!(f, "bounds: none, ")?;
        }
        write!(f, "states: {:?}", self.states)?;
        Ok(())
    }
}

impl fmt::Display for LayerConfigure {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "size: {} × {}", self.size.0, self.size.1)?;
        Ok(())
    }
}

impl Client {
    /// Lock the session with a lock surface on every output (acked, no buffer).
    pub fn lock_session(&mut self) {
        let state = &mut self.state;
        let lock = state.session_lock_manager.as_ref().unwrap().lock(&state.qh, ());
        let outputs: Vec<WlOutput> = state.outputs.keys().cloned().collect();
        for output in outputs {
            let surface = state.create_surface();
            let lock_surface = lock.get_lock_surface(&surface, &output, &state.qh, ());
            state.lock_surfaces.push((lock_surface, surface, output));
        }
        state.session_lock = Some(lock);
        self.connection.flush().unwrap();
    }

    /// Unlock: the lock client says the person is back.
    pub fn unlock_session(&mut self) {
        if let Some(lock) = self.state.session_lock.take() {
            lock.unlock_and_destroy();
        }
        self.connection.flush().unwrap();
    }

    /// Give every lock surface a buffer of `w`×`h` (a viewported single pixel), so it maps.
    pub fn draw_lock_surfaces(&mut self, w: i32, h: i32, rgba: [u8; 4]) {
        let state = &mut self.state;
        let spbm = state.spbm.clone().unwrap();
        let viewporter = state.viewporter.clone().unwrap();
        for (_, surface, _) in &state.lock_surfaces {
            let viewport = viewporter.get_viewport(surface, &state.qh, ());
            viewport.set_destination(w, h);
            let [r, g, b, a] = spb_channels(rgba);
            let buffer = spbm.create_u32_rgba_buffer(r, g, b, a, &state.qh, ());
            surface.attach(Some(&buffer), 0, 0);
            surface.commit();
        }
        self.connection.flush().unwrap();
    }

    pub fn new(stream: UnixStream) -> Self {
        let id = ClientId::next();

        let event_loop = EventLoop::try_new().unwrap();
        let backend = Backend::connect(stream).unwrap();
        let connection = Connection::from_backend(backend);
        let queue = connection.new_event_queue();
        let qh = queue.handle();
        WaylandSource::new(connection.clone(), queue)
            .insert(event_loop.handle())
            .unwrap();

        let display = connection.display();
        let _registry = display.get_registry(&qh, ());
        connection.flush().unwrap();

        let state = State {
            qh: qh.clone(),
            globals: Vec::new(),
            registry: None,
            pointer_events: Vec::new(),
            key_serial: None,
            touch_serial: None,
            bare_viewports: Vec::new(),
            drags_cancelled: 0,
            icon_sizes: Vec::new(),
            outputs: HashMap::new(),
            surfaces: HashMap::new(),
            seats: HashMap::new(),
            compositor: None,
            shm: None,
            decoration_manager: None,
            decoration_modes: HashMap::new(),
            xdg_wm_base: None,
            layer_shell: None,
            virtual_pointer_manager: None,
            spbm: None,
            viewporter: None,
            ksim: None,
            wlr_toplevel_manager: None,
            ext_toplevel_list: None,
            wlr_toplevels: Vec::new(),
            ext_toplevels: Vec::new(),
            workspace_manager: None,
            ws_groups: Vec::new(),
            ws_handles: Vec::new(),
            ws_done_count: 0,
            gamma_manager: None,
            output_manager: None,
            power_manager: None,
            screencopy_manager: None,
            focus_grab_manager: None,
            tearing_manager: None,
            background_effect_manager: None,
            background_effect_caps: None,
            fifo_manager: None,
            commit_timing_manager: None,
            content_type_manager: None,
            pointer_constraints: None,
            locked_pointers: Vec::new(),
            focus_grabs_cleared: Vec::new(),
            input_method_keys: 0,
            session_events: Vec::new(),
            toplevels_restored: Vec::new(),
            output_source_manager: None,
            toplevel_source_manager: None,
            copy_capture_manager: None,
            capture_sessions: Vec::new(),
            capture_frames: Vec::new(),
            cursor_sessions: Vec::new(),
            screencopy_frames: Vec::new(),
            power_controls: Vec::new(),
            output_serial: None,
            heads: Vec::new(),
            head_modes: HashMap::new(),
            output_confs: HashMap::new(),
            gamma_controls: Vec::new(),
            windows: Vec::new(),
            popups: Vec::new(),
            layers: Vec::new(),
            session_lock_manager: None,
            session_lock: None,
            session_locked: false,
            lock_surfaces: Vec::new(),
        };

        Self {
            id,
            event_loop,
            connection,
            qh,
            display,
            state,
        }
    }

    pub fn dispatch(&mut self) {
        self.event_loop.dispatch(Duration::ZERO, &mut self.state).unwrap();

        if let Some(error) = self.connection.protocol_error() {
            panic!("{error}");
        }
    }

    pub fn send_sync(&self) -> Arc<SyncData> {
        let data = Arc::new(SyncData::default());
        self.display.sync(&self.qh, data.clone());
        self.connection.flush().unwrap();
        data
    }

    pub fn create_window(&mut self) -> &mut Window {
        self.state.create_window()
    }

    pub fn window(&mut self, surface: &WlSurface) -> &mut Window {
        self.state.window(surface)
    }

    pub fn create_layer(
        &mut self,
        output: Option<&WlOutput>,
        layer: zwlr_layer_shell_v1::Layer,
        namespace: &str,
    ) -> &mut LayerSurface {
        self.state.create_layer(output, layer, namespace.to_owned())
    }

    pub fn layer(&mut self, surface: &WlSurface) -> &mut LayerSurface {
        self.state.layer(surface)
    }

    pub fn output(&mut self, name: &str) -> WlOutput {
        self.state
            .outputs
            .iter()
            .find(|(_, v)| *v == name)
            .unwrap()
            .0
            .clone()
    }
}

impl State {
    /// Use up the freed object ids below `surface`'s, so the next object gets a higher one and
    /// a disconnect destroys it after that surface.
    pub fn use_ids_below(&mut self, surface: &WlSurface) {
        while self.create_surface().id().protocol_id() < surface.id().protocol_id() {}
    }

    /// Swap the wl_keyboard for a new one with a higher object id than `surface`.
    pub fn renew_keyboard_after(&mut self, surface: &WlSurface) {
        self.use_ids_below(surface);
        for (seat, data) in &mut self.seats {
            if let Some(old) = data.keyboard.take() {
                old.proxy.release();
            }
            data.keyboard = Some(Keyboard {
                proxy: seat.get_keyboard(&self.qh, seat.clone()),
                surface: None,
            });
        }
    }

    /// Swap the wl_pointer for a new one with a higher object id than `surface`.
    pub fn renew_pointer_after(&mut self, surface: &WlSurface) {
        self.use_ids_below(surface);
        for (seat, data) in &mut self.seats {
            if let Some(old) = data.pointer.take() {
                old.release();
            }
            data.pointer = Some(seat.get_pointer(&self.qh, ()));
        }
    }

    pub fn create_surface(&mut self) -> WlSurface {
        let compositor = self.compositor.as_ref().unwrap();
        let surface = compositor.create_surface(&self.qh, ());
        self.surfaces.insert(
            surface.clone(),
            Surface {
                keyboard_events_received: Vec::new(),
                keyboard_events_looked_at: 0,
            },
        );
        surface
    }

    pub fn create_window(&mut self) -> &mut Window {
        let surface = self.create_surface();
        self.create_window_on(surface)
    }

    /// Give an existing surface the toplevel role.
    pub fn create_window_on(&mut self, surface: WlSurface) -> &mut Window {
        let xdg_wm_base = self.xdg_wm_base.as_ref().unwrap();
        let viewporter = self.viewporter.as_ref().unwrap();

        let xdg_surface = xdg_wm_base.get_xdg_surface(&surface, &self.qh, ());
        let xdg_toplevel = xdg_surface.get_toplevel(&self.qh, ());
        let viewport = viewporter.get_viewport(&surface, &self.qh, ());

        let window = Window {
            qh: self.qh.clone(),
            spbm: self.spbm.clone().unwrap(),
            shm: self.shm.clone().unwrap(),

            surface,
            xdg_surface,
            xdg_toplevel,
            viewport,
            pending_configure: Configure::default(),
            configures_received: Vec::new(),
            close_requested: false,
            last_acked: None,

            configures_looked_at: 0,
        };

        self.windows.push(window);
        self.windows.last_mut().unwrap()
    }

    pub fn window(&mut self, surface: &WlSurface) -> &mut Window {
        self.windows.iter_mut().find(|w| w.surface == *surface).unwrap()
    }

    /// A 100x100 xdg_popup on the window or layer surface `parent`, asking for a grab with `serial` when
    /// `grab` is set, and committed once (no buffer) so the compositor configures it.
    pub fn create_popup(&mut self, parent: &WlSurface, grab: Option<u32>) -> WlSurface {
        let layer = self.layers.iter().find(|l| l.surface == *parent);
        let layer = layer.map(|l| l.layer_surface.clone());
        let parent = layer.is_none().then(|| self.window(parent).xdg_surface.clone());
        let surface = self.create_surface();
        let xdg_wm_base = self.xdg_wm_base.as_ref().unwrap();
        let positioner = xdg_wm_base.create_positioner(&self.qh, ());
        positioner.set_size(100, 100);
        positioner.set_anchor_rect(0, 0, 10, 10);
        let xdg_surface = xdg_wm_base.get_xdg_surface(&surface, &self.qh, ());
        let xdg_popup = xdg_surface.get_popup(parent.as_ref(), &positioner, &self.qh, ());
        if let Some(layer) = layer {
            layer.get_popup(&xdg_popup);
        }
        positioner.destroy();
        if let Some(serial) = grab {
            let seat = self.seats.keys().next().unwrap();
            xdg_popup.grab(seat, serial);
        }
        surface.commit();
        self.popups.push(Popup {
            surface: surface.clone(),
            xdg_surface,
            xdg_popup,
            configures_received: Vec::new(),
            done: false,
        });
        surface
    }

    pub fn popup(&mut self, surface: &WlSurface) -> &mut Popup {
        self.popups.iter_mut().find(|p| p.surface == *surface).unwrap()
    }

    pub fn create_layer(
        &mut self,
        output: Option<&WlOutput>,
        layer: zwlr_layer_shell_v1::Layer,
        namespace: String,
    ) -> &mut LayerSurface {
        let surface = self.create_surface();

        let layer_shell = self.layer_shell.as_ref().unwrap();
        let viewporter = self.viewporter.as_ref().unwrap();

        let layer_surface = layer_shell.get_layer_surface(&surface, output, layer, namespace, &self.qh, ());
        let viewport = viewporter.get_viewport(&surface, &self.qh, ());

        let layer_surface = LayerSurface {
            qh: self.qh.clone(),
            spbm: self.spbm.clone().unwrap(),
            shm: self.shm.clone().unwrap(),

            surface,
            layer_surface,
            viewport,
            configures_received: Vec::new(),
            close_requested: false,

            configures_looked_at: 0,
        };

        self.layers.push(layer_surface);
        self.layers.last_mut().unwrap()
    }

    pub fn layer(&mut self, surface: &WlSurface) -> &mut LayerSurface {
        self.layers.iter_mut().find(|w| w.surface == *surface).unwrap()
    }

    pub fn recent_keyboard_events(
        &mut self,
        surface: &WlSurface,
    ) -> impl Iterator<Item = &KeyboardEvent> + '_ {
        let surface = self.surfaces.get_mut(surface).unwrap();
        surface.recent_keyboard_events()
    }

    /// Bind a global most tests don't use.
    pub fn bind<I>(&self) -> I
    where
        I: wayland_client::Proxy + 'static,
        State: Dispatch<I, ()>,
    {
        let global = self
            .globals
            .iter()
            .find(|g| g.interface == I::interface().name)
            .unwrap_or_else(|| panic!("no {}", I::interface().name));
        let version = min(global.version, I::interface().version);
        self.registry
            .as_ref()
            .unwrap()
            .bind(global.name, version, &self.qh, ())
    }

    pub fn pointer(&self) -> WlPointer {
        self.seats
            .values()
            .find_map(|s| s.pointer.clone())
            .expect("a wl_pointer")
    }

    /// The serial of the last `wl_pointer.enter`.
    pub fn enter_serial(&self) -> u32 {
        self.pointer_events
            .iter()
            .rev()
            .find_map(|e| match e {
                wl_pointer::Event::Enter { serial, .. } => Some(*serial),
                _ => None,
            })
            .expect("the pointer entered")
    }

    /// The serial of the last button press.
    pub fn press_serial(&self) -> u32 {
        self.pointer_events
            .iter()
            .rev()
            .find_map(|e| match e {
                wl_pointer::Event::Button {
                    serial,
                    state: wayland_client::WEnum::Value(wl_pointer::ButtonState::Pressed),
                    ..
                } => Some(*serial),
                _ => None,
            })
            .expect("a button press")
    }

    /// Start a drag of one text/plain item from `origin`, with a `w`×`h` icon.
    pub fn start_drag(
        &mut self,
        origin: &WlSurface,
        serial: u32,
        (w, h): (i32, i32),
        rgba: [u8; 4],
    ) -> WlSurface {
        let manager: WlDataDeviceManager = self.bind();
        let seat = self.seats.keys().next().unwrap().clone();
        let device = manager.get_data_device(&seat, &self.qh, ());
        let source = manager.create_data_source(&self.qh, ());
        source.offer("text/plain".into());
        source.set_actions(wayland_client::protocol::wl_data_device_manager::DndAction::Copy);
        let icon = self.create_surface();
        device.start_drag(Some(&source), origin, Some(&icon), serial);
        self.fill_surface(&icon, (w, h), rgba);
        icon
    }

    /// Give a bare surface a solid `w`×`h` buffer. Its viewport is kept in `bare_viewports`.
    pub fn fill_surface(&mut self, surface: &WlSurface, (w, h): (i32, i32), rgba: [u8; 4]) {
        let viewport = self
            .viewporter
            .as_ref()
            .unwrap()
            .get_viewport(surface, &self.qh, ());
        viewport.set_destination(w, h);
        self.bare_viewports.push((surface.clone(), viewport));
        let [r, g, b, a] = spb_channels(rgba);
        let spbm = self.spbm.as_ref().unwrap();
        let buffer = spbm.create_u32_rgba_buffer(r, g, b, a, &self.qh, ());
        surface.attach(Some(&buffer), 0, 0);
        surface.commit();
    }

    /// A persistent pointer lock on `surface` (mouse-look in a game).
    pub fn lock_pointer(&mut self, surface: &WlSurface) -> ZwpLockedPointerV1 {
        let pointer = self.pointer();
        let lock = self.pointer_constraints.as_ref().unwrap().lock_pointer(
            surface,
            &pointer,
            None,
            zwp_pointer_constraints_v1::Lifetime::Persistent,
            &self.qh,
            (),
        );
        self.locked_pointers.push((lock.clone(), Vec::new()));
        lock
    }

    /// `locked`/`unlocked` events of a lock since the last call: true for `locked`.
    pub fn lock_events(&mut self, lock: &ZwpLockedPointerV1) -> Vec<bool> {
        self.locked_pointers
            .iter_mut()
            .find(|(l, _)| l == lock)
            .map(|(_, e)| std::mem::take(e))
            .unwrap_or_default()
    }

    pub fn inhibit_shortcuts(&self, surface: &WlSurface) -> ZwpKeyboardShortcutsInhibitorV1 {
        let ksim = self.ksim.as_ref().unwrap();
        let seat = self.seats.keys().next().unwrap();
        ksim.inhibit_shortcuts(surface, seat, &self.qh, ())
    }
}

/// 8-bit RGBA to the single-pixel-buffer's u32 channels (premultiplied by the caller).
fn spb_channels(rgba: [u8; 4]) -> [u32; 4] {
    rgba.map(|c| (c as u32) * (u32::MAX / 255))
}

impl Window {
    /// Attach a solid-colour shm buffer of `w`×`h` (goes through the texture shader path,
    /// unlike single-pixel buffers).
    pub fn attach_shm(&self, w: i32, h: i32, rgba: [u8; 4]) {
        let buffer = shm_buffer(&self.shm, &self.qh, w, h, rgba);
        self.viewport.set_destination(-1, -1);
        self.surface.attach(Some(&buffer), 0, 0);
        self.surface.damage_buffer(0, 0, w, h);
    }

    /// Attach a solid-colour single-pixel buffer (scaled by the viewport).
    pub fn attach_color(&self, rgba: [u8; 4]) {
        let [r, g, b, a] = spb_channels(rgba);
        let buffer = self.spbm.create_u32_rgba_buffer(r, g, b, a, &self.qh, ());
        self.surface.attach(Some(&buffer), 0, 0);
    }

    pub fn set_app_id(&self, app_id: &str) {
        self.xdg_toplevel.set_app_id(app_id.to_owned());
    }

    pub fn commit(&self) {
        self.surface.commit();
    }

    /// Ack the newest configure, unless it was already acked.
    pub fn ack_last(&mut self) {
        let serial = self.configures_received.last().unwrap().0;
        if self.last_acked != Some(serial) {
            self.xdg_surface.ack_configure(serial);
            self.last_acked = Some(serial);
        }
    }

    pub fn ack_last_and_commit(&mut self) {
        self.ack_last();
        self.commit();
    }

    pub fn attach_new_buffer(&self) {
        let buffer = self.spbm.create_u32_rgba_buffer(0, 0, 0, 0, &self.qh, ());
        self.surface.attach(Some(&buffer), 0, 0);
    }

    pub fn attach_null(&self) {
        self.surface.attach(None, 0, 0);
    }

    pub fn set_size(&self, w: u16, h: u16) {
        self.viewport.set_destination(i32::from(w), i32::from(h));
    }

    pub fn set_fullscreen(&self, output: Option<&WlOutput>) {
        self.xdg_toplevel.set_fullscreen(output);
    }

    pub fn unset_fullscreen(&self) {
        self.xdg_toplevel.unset_fullscreen();
    }

    pub fn set_maximized(&self) {
        self.xdg_toplevel.set_maximized();
    }

    pub fn unset_maximized(&self) {
        self.xdg_toplevel.unset_maximized();
    }

    pub fn set_parent(&self, parent: Option<&XdgToplevel>) {
        self.xdg_toplevel.set_parent(parent);
    }

    pub fn set_title(&self, title: &str) {
        self.xdg_toplevel.set_title(title.to_owned());
    }

    pub fn recent_configures(&mut self) -> impl Iterator<Item = &Configure> {
        let start = self.configures_looked_at;
        self.configures_looked_at = self.configures_received.len();
        self.configures_received[start..].iter().map(|(_, c)| c)
    }

    pub fn format_recent_configures(&mut self) -> String {
        let mut buf = String::new();
        for configure in self.recent_configures() {
            if !buf.is_empty() {
                buf.push('\n');
            }
            write!(buf, "{configure}").unwrap();
        }
        buf
    }
}

impl LayerSurface {
    /// Attach a solid-colour shm buffer of `w`×`h` (the texture path, unlike `attach_color`).
    pub fn attach_shm(&self, w: i32, h: i32, rgba: [u8; 4]) {
        let buffer = shm_buffer(&self.shm, &self.qh, w, h, rgba);
        self.viewport.set_destination(-1, -1);
        self.surface.attach(Some(&buffer), 0, 0);
        self.surface.damage_buffer(0, 0, w, h);
    }

    pub fn attach_color(&self, rgba: [u8; 4]) {
        let [r, g, b, a] = spb_channels(rgba);
        let buffer = self.spbm.create_u32_rgba_buffer(r, g, b, a, &self.qh, ());
        self.surface.attach(Some(&buffer), 0, 0);
    }

    pub fn commit(&self) {
        self.surface.commit();
    }

    pub fn ack_last(&self) {
        let serial = self.configures_received.last().unwrap().0;
        self.layer_surface.ack_configure(serial);
    }

    pub fn ack_last_and_commit(&self) {
        self.ack_last();
        self.commit();
    }

    pub fn set_configure_props(&self, props: LayerConfigureProps) {
        let LayerConfigureProps {
            size,
            anchor,
            exclusive_zone,
            margin,
            kb_interactivity,
            layer,
            exclusive_edge,
        } = props;

        if let Some(x) = size {
            self.layer_surface.set_size(x.0, x.1);
        }
        if let Some(x) = anchor {
            self.layer_surface.set_anchor(x);
        }
        if let Some(x) = exclusive_zone {
            self.layer_surface.set_exclusive_zone(x);
        }
        if let Some(x) = margin {
            self.layer_surface.set_margin(x.top, x.right, x.bottom, x.left);
        }
        if let Some(x) = kb_interactivity {
            self.layer_surface.set_keyboard_interactivity(x);
        }
        if let Some(x) = layer {
            self.layer_surface.set_layer(x);
        }
        if let Some(x) = exclusive_edge {
            self.layer_surface.set_exclusive_edge(x);
        }
    }

    pub fn attach_new_buffer(&self) {
        let buffer = self.spbm.create_u32_rgba_buffer(0, 0, 0, 0, &self.qh, ());
        self.surface.attach(Some(&buffer), 0, 0);
    }

    pub fn attach_null(&self) {
        self.surface.attach(None, 0, 0);
    }

    pub fn set_size(&self, w: u16, h: u16) {
        self.viewport.set_destination(i32::from(w), i32::from(h));
    }

    pub fn recent_configures(&mut self) -> impl Iterator<Item = &LayerConfigure> {
        let start = self.configures_looked_at;
        self.configures_looked_at = self.configures_received.len();
        self.configures_received[start..].iter().map(|(_, c)| c)
    }

    pub fn format_recent_configures(&mut self) -> String {
        let mut buf = String::new();
        for configure in self.recent_configures() {
            if !buf.is_empty() {
                buf.push('\n');
            }
            write!(buf, "{configure}").unwrap();
        }
        buf
    }
}

impl Surface {
    pub fn recent_keyboard_events(&mut self) -> impl Iterator<Item = &KeyboardEvent> {
        let start = self.keyboard_events_looked_at;
        self.keyboard_events_looked_at = self.keyboard_events_received.len();
        self.keyboard_events_received[start..].iter()
    }
}

impl Dispatch<WlCallback, Arc<SyncData>> for State {
    fn event(
        _state: &mut Self,
        _proxy: &WlCallback,
        event: <WlCallback as wayland_client::Proxy>::Event,
        data: &Arc<SyncData>,
        _conn: &Connection,
        _qhandle: &QueueHandle<Self>,
    ) {
        match event {
            wl_callback::Event::Done { .. } => data.done.store(true, Ordering::Relaxed),
            _ => unreachable!(),
        }
    }
}

impl Dispatch<WlRegistry, ()> for State {
    fn event(
        state: &mut Self,
        registry: &WlRegistry,
        event: <WlRegistry as wayland_client::Proxy>::Event,
        _data: &(),
        _conn: &Connection,
        qh: &QueueHandle<Self>,
    ) {
        match event {
            wl_registry::Event::Global {
                name,
                interface,
                version,
            } => {
                if interface == ZxdgDecorationManagerV1::interface().name {
                    let version = min(version, ZxdgDecorationManagerV1::interface().version);
                    state.decoration_manager = Some(registry.bind(name, version, qh, ()));
                } else if interface == WlShm::interface().name {
                    let version = min(version, WlShm::interface().version);
                    state.shm = Some(registry.bind(name, version, qh, ()));
                } else if interface == WlCompositor::interface().name {
                    let version = min(version, WlCompositor::interface().version);
                    state.compositor = Some(registry.bind(name, version, qh, ()));
                } else if interface == XdgWmBase::interface().name {
                    let version = min(version, XdgWmBase::interface().version);
                    state.xdg_wm_base = Some(registry.bind(name, version, qh, ()));
                } else if interface == ZwlrLayerShellV1::interface().name {
                    let version = min(version, ZwlrLayerShellV1::interface().version);
                    state.layer_shell = Some(registry.bind(name, version, qh, ()));
                } else if interface == ZwlrVirtualPointerManagerV1::interface().name {
                    let version = min(version, ZwlrVirtualPointerManagerV1::interface().version);
                    state.virtual_pointer_manager = Some(registry.bind(name, version, qh, ()));
                } else if interface == WpSinglePixelBufferManagerV1::interface().name {
                    let version = min(version, WpSinglePixelBufferManagerV1::interface().version);
                    state.spbm = Some(registry.bind(name, version, qh, ()));
                } else if interface == WpViewporter::interface().name {
                    let version = min(version, WpViewporter::interface().version);
                    state.viewporter = Some(registry.bind(name, version, qh, ()));
                } else if interface == ExtSessionLockManagerV1::interface().name {
                    state.session_lock_manager = Some(registry.bind(name, 1, qh, ()));
                } else if interface == WlOutput::interface().name {
                    let version = min(version, WlOutput::interface().version);
                    let output = registry.bind(name, version, qh, ());
                    state.outputs.insert(output, String::new());
                } else if interface == WlSeat::interface().name {
                    let version = min(version, WlSeat::interface().version);
                    state
                        .seats
                        .insert(registry.bind(name, version, qh, ()), Seat::default());
                } else if interface == ZwlrForeignToplevelManagerV1::interface().name {
                    let version = min(version, ZwlrForeignToplevelManagerV1::interface().version);
                    state.wlr_toplevel_manager = Some(registry.bind(name, version, qh, ()));
                } else if interface == ExtOutputImageCaptureSourceManagerV1::interface().name {
                    state.output_source_manager = Some(registry.bind(name, 1, qh, ()));
                } else if interface == ExtForeignToplevelImageCaptureSourceManagerV1::interface().name {
                    state.toplevel_source_manager = Some(registry.bind(name, 1, qh, ()));
                } else if interface == ExtImageCopyCaptureManagerV1::interface().name {
                    state.copy_capture_manager = Some(registry.bind(name, 1, qh, ()));
                } else if interface == WpFifoManagerV1::interface().name {
                    state.fifo_manager = Some(registry.bind(name, 1, qh, ()));
                } else if interface == WpCommitTimingManagerV1::interface().name {
                    state.commit_timing_manager = Some(registry.bind(name, 1, qh, ()));
                } else if interface == ExtBackgroundEffectManagerV1::interface().name {
                    state.background_effect_manager = Some(registry.bind(name, 1, qh, ()));
                } else if interface == WpTearingControlManagerV1::interface().name {
                    state.tearing_manager = Some(registry.bind(name, 1, qh, ()));
                } else if interface == WpContentTypeManagerV1::interface().name {
                    state.content_type_manager = Some(registry.bind(name, 1, qh, ()));
                } else if interface == HyprlandFocusGrabManagerV1::interface().name {
                    state.focus_grab_manager = Some(registry.bind(name, 1, qh, ()));
                } else if interface == ZwlrScreencopyManagerV1::interface().name {
                    let version = min(version, ZwlrScreencopyManagerV1::interface().version);
                    state.screencopy_manager = Some(registry.bind(name, version, qh, ()));
                } else if interface == ZwlrOutputPowerManagerV1::interface().name {
                    let version = min(version, ZwlrOutputPowerManagerV1::interface().version);
                    state.power_manager = Some(registry.bind(name, version, qh, ()));
                } else if interface == ZwlrOutputManagerV1::interface().name {
                    let version = min(version, ZwlrOutputManagerV1::interface().version);
                    state.output_manager = Some(registry.bind(name, version, qh, ()));
                } else if interface == ZwlrGammaControlManagerV1::interface().name {
                    let version = min(version, ZwlrGammaControlManagerV1::interface().version);
                    state.gamma_manager = Some(registry.bind(name, version, qh, ()));
                } else if interface == ExtWorkspaceManagerV1::interface().name {
                    let version = min(version, ExtWorkspaceManagerV1::interface().version);
                    state.workspace_manager = Some(registry.bind(name, version, qh, ()));
                } else if interface == ExtForeignToplevelListV1::interface().name {
                    let version = min(version, ExtForeignToplevelListV1::interface().version);
                    state.ext_toplevel_list = Some(registry.bind(name, version, qh, ()));
                } else if interface == ZwpPointerConstraintsV1::interface().name {
                    state.pointer_constraints = Some(registry.bind(name, 1, qh, ()));
                } else if interface == ZwpKeyboardShortcutsInhibitManagerV1::interface().name {
                    let version = min(version, ZwpKeyboardShortcutsInhibitManagerV1::interface().version);
                    state.ksim = Some(registry.bind(name, version, qh, ()));
                }

                let global = Global {
                    name,
                    interface,
                    version,
                };
                state.globals.push(global);
                state.registry = Some(registry.clone());
            }
            wl_registry::Event::GlobalRemove { .. } => (),
            _ => unreachable!(),
        }
    }
}

impl Dispatch<WlOutput, ()> for State {
    fn event(
        state: &mut Self,
        output: &WlOutput,
        event: <WlOutput as wayland_client::Proxy>::Event,
        _data: &(),
        _conn: &Connection,
        _qhandle: &QueueHandle<Self>,
    ) {
        match event {
            wl_output::Event::Geometry { .. } => (),
            wl_output::Event::Mode { .. } => (),
            wl_output::Event::Done => (),
            wl_output::Event::Scale { .. } => (),
            wl_output::Event::Name { name } => {
                *state.outputs.get_mut(output).unwrap() = name;
            }
            wl_output::Event::Description { .. } => (),
            _ => unreachable!(),
        }
    }
}

impl Dispatch<WlSeat, ()> for State {
    fn event(
        state: &mut Self,
        seat: &WlSeat,
        event: <WlSeat as wayland_client::Proxy>::Event,
        _data: &(),
        _conn: &Connection,
        qh: &QueueHandle<Self>,
    ) {
        let caps = match &event {
            wl_seat::Event::Capabilities { capabilities } => (*capabilities).into_result().ok(),
            _ => None,
        };
        match event {
            wl_seat::Event::Capabilities { capabilities } => {
                let capabilities = capabilities.into_result().unwrap();
                let data = state.seats.get_mut(seat).unwrap();

                if capabilities.contains(wl_seat::Capability::Keyboard) {
                    if data.keyboard.is_none() {
                        let keyboard = Keyboard {
                            proxy: seat.get_keyboard(qh, seat.clone()),
                            surface: None,
                        };
                        data.keyboard = Some(keyboard);
                    }
                } else {
                    if let Some(keyboard) = data.keyboard.take() {
                        keyboard.proxy.release();
                    }
                }
            }
            wl_seat::Event::Name { .. } => (),
            _ => unreachable!(),
        }
        if let Some(caps) = caps {
            let data = state.seats.get_mut(seat).unwrap();
            if caps.contains(wl_seat::Capability::Pointer) && data.pointer.is_none() {
                data.pointer = Some(seat.get_pointer(qh, ()));
            }
            let touch = caps.contains(wl_seat::Capability::Touch);
            if touch && data.touch.is_none() {
                data.touch = Some(seat.get_touch(qh, seat.clone()));
            } else if !touch && let Some(t) = data.touch.take() {
                t.release();
            }
        }
    }
}

impl Dispatch<WlTouch, WlSeat> for State {
    fn event(
        state: &mut Self,
        _touch: &WlTouch,
        event: wl_touch::Event,
        seat: &WlSeat,
        _conn: &Connection,
        _qhandle: &QueueHandle<Self>,
    ) {
        if let wl_touch::Event::Down { serial, .. } = event {
            state.touch_serial = Some(serial);
        }
        let seat = state.seats.get_mut(seat).unwrap();
        let e = match event {
            wl_touch::Event::Down {
                surface, id, x, y, ..
            } => TouchEvent::Down { surface, id, x, y },
            wl_touch::Event::Motion { id, x, y, .. } => TouchEvent::Motion { id, x, y },
            wl_touch::Event::Up { id, .. } => TouchEvent::Up { id },
            wl_touch::Event::Frame => TouchEvent::Frame,
            wl_touch::Event::Cancel => TouchEvent::Cancel,
            _ => return,
        };
        seat.touch_events.push(e);
    }
}

impl Dispatch<WlKeyboard, WlSeat> for State {
    fn event(
        state: &mut Self,
        _keyboard: &WlKeyboard,
        event: <WlKeyboard as wayland_client::Proxy>::Event,
        seat: &WlSeat,
        _conn: &Connection,
        _qhandle: &QueueHandle<Self>,
    ) {
        let seat = state.seats.get_mut(seat).unwrap();
        let keyboard = seat.keyboard.as_mut().unwrap();

        match event {
            wl_keyboard::Event::Keymap { .. } => (),
            wl_keyboard::Event::Enter { surface, keys, .. } => {
                keyboard.surface = Some(surface.clone());

                let event = KeyboardEvent::Enter { keys };
                let surface = state.surfaces.get_mut(&surface).unwrap();
                surface.keyboard_events_received.push(event);
            }
            wl_keyboard::Event::Leave { .. } => {
                let surface = keyboard.surface.take().unwrap();

                let event = KeyboardEvent::Leave;
                let surface = state.surfaces.get_mut(&surface).unwrap();
                surface.keyboard_events_received.push(event);
            }
            wl_keyboard::Event::Key {
                key,
                state: key_state,
                serial,
                ..
            } => {
                state.key_serial = Some(serial);
                let key_state = key_state.into_result().unwrap();
                let surface = keyboard.surface.clone().unwrap();

                let event = KeyboardEvent::Key {
                    key,
                    state: key_state,
                };
                let surface = state.surfaces.get_mut(&surface).unwrap();
                surface.keyboard_events_received.push(event);
            }
            wl_keyboard::Event::Modifiers {
                mods_depressed,
                mods_latched,
                mods_locked,
                group,
                ..
            } => {
                let surface = keyboard.surface.clone().unwrap();

                let event = KeyboardEvent::Modifiers {
                    depressed: mods_depressed,
                    latched: mods_latched,
                    locked: mods_locked,
                    group,
                };
                let surface = state.surfaces.get_mut(&surface).unwrap();
                surface.keyboard_events_received.push(event);
            }
            wl_keyboard::Event::RepeatInfo { .. } => (),
            _ => unreachable!(),
        }
    }
}

impl Dispatch<WlCompositor, ()> for State {
    fn event(
        _state: &mut Self,
        _proxy: &WlCompositor,
        _event: <WlCompositor as wayland_client::Proxy>::Event,
        _data: &(),
        _conn: &Connection,
        _qhandle: &QueueHandle<Self>,
    ) {
        unreachable!()
    }
}

impl Dispatch<XdgWmBase, ()> for State {
    fn event(
        _state: &mut Self,
        xdg_wm_base: &XdgWmBase,
        event: <XdgWmBase as wayland_client::Proxy>::Event,
        _data: &(),
        _conn: &Connection,
        _qhandle: &QueueHandle<Self>,
    ) {
        match event {
            xdg_wm_base::Event::Ping { serial } => {
                xdg_wm_base.pong(serial);
            }
            _ => unreachable!(),
        }
    }
}

impl Dispatch<ZwlrLayerShellV1, ()> for State {
    fn event(
        _state: &mut Self,
        _proxy: &ZwlrLayerShellV1,
        _event: <ZwlrLayerShellV1 as wayland_client::Proxy>::Event,
        _data: &(),
        _conn: &Connection,
        _qhandle: &QueueHandle<Self>,
    ) {
        unreachable!()
    }
}

wayland_client::delegate_noop!(State: ZwlrVirtualPointerManagerV1);
wayland_client::delegate_noop!(State: ZwlrVirtualPointerV1);
wayland_client::delegate_noop!(State: WpPointerWarpV1);
wayland_client::delegate_noop!(State: WpAlphaModifierV1);
wayland_client::delegate_noop!(State: WpAlphaModifierSurfaceV1);
wayland_client::delegate_noop!(State: XdgToplevelIconV1);
wayland_client::delegate_noop!(State: XdgToplevelTagManagerV1);
wayland_client::delegate_noop!(State: XdgWmDialogV1);
wayland_client::delegate_noop!(State: XdgDialogV1);
wayland_client::delegate_noop!(State: XdgSystemBellV1);
wayland_client::delegate_noop!(State: WlFixes);
wayland_client::delegate_noop!(State: WlSubcompositor);
wayland_client::delegate_noop!(State: WlSubsurface);

impl Dispatch<XdgToplevelIconManagerV1, ()> for State {
    fn event(
        state: &mut Self,
        _proxy: &XdgToplevelIconManagerV1,
        event: xdg_toplevel_icon_manager_v1::Event,
        _data: &(),
        _conn: &Connection,
        _qhandle: &QueueHandle<Self>,
    ) {
        if let xdg_toplevel_icon_manager_v1::Event::IconSize { size } = event {
            state.icon_sizes.push(size);
        }
    }
}

impl Dispatch<WlSurface, ()> for State {
    fn event(
        _state: &mut Self,
        _proxy: &WlSurface,
        event: <WlSurface as wayland_client::Proxy>::Event,
        _data: &(),
        _conn: &Connection,
        _qhandle: &QueueHandle<Self>,
    ) {
        match event {
            wl_surface::Event::Enter { .. } => (),
            wl_surface::Event::Leave { .. } => (),
            wl_surface::Event::PreferredBufferScale { .. } => (),
            wl_surface::Event::PreferredBufferTransform { .. } => (),
            _ => unreachable!(),
        }
    }
}

impl Dispatch<XdgSurface, ()> for State {
    fn event(
        state: &mut Self,
        xdg_surface: &XdgSurface,
        event: <XdgSurface as wayland_client::Proxy>::Event,
        _data: &(),
        _conn: &Connection,
        _qhandle: &QueueHandle<Self>,
    ) {
        match event {
            xdg_surface::Event::Configure { serial } => {
                if let Some(popup) = state.popups.iter_mut().find(|p| p.xdg_surface == *xdg_surface) {
                    popup.configures_received.push(serial);
                    return;
                }
                let window = state
                    .windows
                    .iter_mut()
                    .find(|w| w.xdg_surface == *xdg_surface)
                    .unwrap();
                let configure = window.pending_configure.clone();
                window.configures_received.push((serial, configure));
            }
            _ => unreachable!(),
        }
    }
}

impl Popup {
    /// Ack the last configure and map it with a solid colour.
    pub fn map(&self, spbm: &WpSinglePixelBufferManagerV1, qh: &QueueHandle<State>) {
        self.xdg_surface
            .ack_configure(*self.configures_received.last().unwrap());
        let [r, g, b, a] = spb_channels([0, 0, 255, 255]);
        let buffer = spbm.create_u32_rgba_buffer(r, g, b, a, qh, ());
        self.surface.attach(Some(&buffer), 0, 0);
        self.surface.commit();
    }
}

wayland_client::delegate_noop!(State: ignore XdgPositioner);

impl Dispatch<XdgPopup, ()> for State {
    fn event(
        state: &mut Self,
        xdg_popup: &XdgPopup,
        event: <XdgPopup as wayland_client::Proxy>::Event,
        _data: &(),
        _conn: &Connection,
        _qhandle: &QueueHandle<Self>,
    ) {
        match event {
            xdg_popup::Event::Configure { .. } | xdg_popup::Event::Repositioned { .. } => (),
            xdg_popup::Event::PopupDone => {
                if let Some(p) = state.popups.iter_mut().find(|p| p.xdg_popup == *xdg_popup) {
                    p.done = true;
                }
            }
            _ => unreachable!(),
        }
    }
}

impl Dispatch<XdgToplevel, ()> for State {
    fn event(
        state: &mut Self,
        xdg_toplevel: &XdgToplevel,
        event: <XdgToplevel as wayland_client::Proxy>::Event,
        _data: &(),
        _conn: &Connection,
        _qhandle: &QueueHandle<Self>,
    ) {
        let window = state
            .windows
            .iter_mut()
            .find(|w| w.xdg_toplevel == *xdg_toplevel)
            .unwrap();

        match event {
            xdg_toplevel::Event::Configure {
                width,
                height,
                states,
            } => {
                let configure = &mut window.pending_configure;
                configure.size = (width, height);
                configure.states = states
                    .as_chunks::<4>()
                    .0
                    .iter()
                    .map(|c| u32::from_ne_bytes(*c))
                    .flat_map(xdg_toplevel::State::try_from)
                    .collect();
            }
            xdg_toplevel::Event::Close => {
                window.close_requested = true;
            }
            xdg_toplevel::Event::ConfigureBounds { width, height } => {
                window.pending_configure.bounds = Some((width, height));
            }
            xdg_toplevel::Event::WmCapabilities { .. } => (),
            _ => unreachable!(),
        }
    }
}

impl Dispatch<ZwlrLayerSurfaceV1, ()> for State {
    fn event(
        state: &mut Self,
        layer_surface: &ZwlrLayerSurfaceV1,
        event: <ZwlrLayerSurfaceV1 as wayland_client::Proxy>::Event,
        _data: &(),
        _conn: &Connection,
        _qhandle: &QueueHandle<Self>,
    ) {
        let layer_surface = state
            .layers
            .iter_mut()
            .find(|w| w.layer_surface == *layer_surface)
            .unwrap();

        match event {
            zwlr_layer_surface_v1::Event::Configure {
                serial,
                width,
                height,
            } => {
                let configure = LayerConfigure {
                    size: (width, height),
                };
                layer_surface.configures_received.push((serial, configure));
            }
            zwlr_layer_surface_v1::Event::Closed => layer_surface.close_requested = true,
            _ => unreachable!(),
        }
    }
}

/// Create an ARGB8888 shm buffer filled with one premultiplied colour.
fn shm_buffer(shm: &WlShm, qh: &QueueHandle<State>, w: i32, h: i32, rgba: [u8; 4]) -> WlBuffer {
    use std::io::Write as _;
    use std::os::fd::{AsFd, FromRawFd, OwnedFd};
    let stride = w * 4;
    let size = (stride * h) as usize;
    // SAFETY: memfd_create with a valid NUL-terminated name.
    let fd = unsafe { libc::memfd_create(c"hecate-test".as_ptr(), libc::MFD_CLOEXEC) };
    assert!(fd >= 0, "memfd_create failed");
    // SAFETY: fd is a fresh, owned descriptor.
    let fd = unsafe { OwnedFd::from_raw_fd(fd) };
    let mut file = std::fs::File::from(fd);
    let [r, g, b, a] = rgba;
    // ARGB8888 is little-endian B, G, R, A in memory.
    let px = [b, g, r, a];
    let mut data = Vec::with_capacity(size);
    for _ in 0..(w * h) {
        data.extend_from_slice(&px);
    }
    file.write_all(&data).unwrap();
    let pool: WlShmPool = shm.create_pool(file.as_fd(), size as i32, qh, ());
    let buffer = pool.create_buffer(0, w, h, stride, wl_shm::Format::Argb8888, qh, ());
    pool.destroy();
    buffer
}

wayland_client::delegate_noop!(State: ignore WlShm);
wayland_client::delegate_noop!(State: ignore ZxdgDecorationManagerV1);

impl Dispatch<ZxdgToplevelDecorationV1, ()> for State {
    fn event(
        state: &mut Self,
        proxy: &ZxdgToplevelDecorationV1,
        event: zxdg_toplevel_decoration_v1::Event,
        _data: &(),
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
    ) {
        if let zxdg_toplevel_decoration_v1::Event::Configure { mode } = event
            && let Ok(mode) = mode.into_result()
        {
            state.decoration_modes.insert(proxy.clone(), mode);
        }
    }
}

impl State {
    /// Create an xdg-decoration object for a window and optionally request a mode.
    pub fn decorate(
        &mut self,
        surface: &WlSurface,
        request: Option<zxdg_toplevel_decoration_v1::Mode>,
    ) -> ZxdgToplevelDecorationV1 {
        let manager = self.decoration_manager.clone().expect("no xdg-decoration global");
        let toplevel = self.window(surface).xdg_toplevel.clone();
        let deco = manager.get_toplevel_decoration(&toplevel, &self.qh, ());
        if let Some(mode) = request {
            deco.set_mode(mode);
        }
        deco
    }
}
wayland_client::delegate_noop!(State: ignore WlShmPool);

impl Dispatch<WlBuffer, ()> for State {
    fn event(
        _state: &mut Self,
        _proxy: &WlBuffer,
        event: <WlBuffer as wayland_client::Proxy>::Event,
        _data: &(),
        _conn: &Connection,
        _qhandle: &QueueHandle<Self>,
    ) {
        match event {
            wl_buffer::Event::Release => (),
            _ => unreachable!(),
        }
    }
}

impl Dispatch<WpSinglePixelBufferManagerV1, ()> for State {
    fn event(
        _state: &mut Self,
        _proxy: &WpSinglePixelBufferManagerV1,
        _event: <WpSinglePixelBufferManagerV1 as wayland_client::Proxy>::Event,
        _data: &(),
        _conn: &Connection,
        _qhandle: &QueueHandle<Self>,
    ) {
        unreachable!()
    }
}

impl Dispatch<WpViewporter, ()> for State {
    fn event(
        _state: &mut Self,
        _proxy: &WpViewporter,
        _event: <WpViewporter as wayland_client::Proxy>::Event,
        _data: &(),
        _conn: &Connection,
        _qhandle: &QueueHandle<Self>,
    ) {
        unreachable!()
    }
}

impl Dispatch<WpViewport, ()> for State {
    fn event(
        _state: &mut Self,
        _proxy: &WpViewport,
        _event: <WpViewport as wayland_client::Proxy>::Event,
        _data: &(),
        _conn: &Connection,
        _qhandle: &QueueHandle<Self>,
    ) {
        unreachable!()
    }
}

impl Dispatch<ZwpPointerConstraintsV1, ()> for State {
    fn event(
        _state: &mut Self,
        _proxy: &ZwpPointerConstraintsV1,
        _event: <ZwpPointerConstraintsV1 as wayland_client::Proxy>::Event,
        _data: &(),
        _conn: &Connection,
        _qhandle: &QueueHandle<Self>,
    ) {
        unreachable!()
    }
}

impl Dispatch<ZwpLockedPointerV1, ()> for State {
    fn event(
        state: &mut Self,
        proxy: &ZwpLockedPointerV1,
        event: zwp_locked_pointer_v1::Event,
        _data: &(),
        _conn: &Connection,
        _qhandle: &QueueHandle<Self>,
    ) {
        let locked = match event {
            zwp_locked_pointer_v1::Event::Locked => true,
            zwp_locked_pointer_v1::Event::Unlocked => false,
            _ => return,
        };
        if let Some((_, events)) = state.locked_pointers.iter_mut().find(|(l, _)| l == proxy) {
            events.push(locked);
        }
    }
}

impl Dispatch<WlPointer, ()> for State {
    fn event(
        state: &mut Self,
        _proxy: &WlPointer,
        event: wl_pointer::Event,
        _data: &(),
        _conn: &Connection,
        _qhandle: &QueueHandle<Self>,
    ) {
        state.pointer_events.push(event);
    }
}

wayland_client::delegate_noop!(State: WlDataDeviceManager);
wayland_client::delegate_noop!(State: ignore WlDataOffer);
wayland_client::delegate_noop!(State: ZwpTextInputManagerV3);
wayland_client::delegate_noop!(State: ignore ZwpTextInputV3);
wayland_client::delegate_noop!(State: ZwpInputMethodManagerV2);
wayland_client::delegate_noop!(State: ignore ZwpInputMethodV2);
wayland_client::delegate_noop!(State: ignore ZwpInputPopupSurfaceV2);

impl Dispatch<ZwpInputMethodKeyboardGrabV2, ()> for State {
    fn event(
        state: &mut Self,
        _proxy: &ZwpInputMethodKeyboardGrabV2,
        event: zwp_input_method_keyboard_grab_v2::Event,
        _data: &(),
        _conn: &Connection,
        _qhandle: &QueueHandle<Self>,
    ) {
        if let zwp_input_method_keyboard_grab_v2::Event::Key { .. } = event {
            state.input_method_keys += 1;
        }
    }
}

impl Dispatch<WlDataDevice, ()> for State {
    fn event(
        _state: &mut Self,
        _proxy: &WlDataDevice,
        _event: wl_data_device::Event,
        _data: &(),
        _conn: &Connection,
        _qhandle: &QueueHandle<Self>,
    ) {
    }

    wayland_client::event_created_child!(State, WlDataDevice, [
        wl_data_device::EVT_DATA_OFFER_OPCODE => (WlDataOffer, ()),
    ]);
}

impl Dispatch<WlDataSource, ()> for State {
    fn event(
        state: &mut Self,
        _proxy: &WlDataSource,
        event: wl_data_source::Event,
        _data: &(),
        _conn: &Connection,
        _qhandle: &QueueHandle<Self>,
    ) {
        if let wl_data_source::Event::Cancelled = event {
            state.drags_cancelled += 1;
        }
    }
}

impl Dispatch<ZwpKeyboardShortcutsInhibitManagerV1, ()> for State {
    fn event(
        _state: &mut Self,
        _proxy: &ZwpKeyboardShortcutsInhibitManagerV1,
        _event: <ZwpKeyboardShortcutsInhibitManagerV1 as wayland_client::Proxy>::Event,
        _data: &(),
        _conn: &Connection,
        _qhandle: &QueueHandle<Self>,
    ) {
        unreachable!()
    }
}

impl Dispatch<ZwpKeyboardShortcutsInhibitorV1, ()> for State {
    fn event(
        _state: &mut Self,
        _proxy: &ZwpKeyboardShortcutsInhibitorV1,
        event: <ZwpKeyboardShortcutsInhibitorV1 as wayland_client::Proxy>::Event,
        _data: &(),
        _conn: &Connection,
        _qhandle: &QueueHandle<Self>,
    ) {
        match event {
            zwp_keyboard_shortcuts_inhibitor_v1::Event::Active => (),
            zwp_keyboard_shortcuts_inhibitor_v1::Event::Inactive => (),
            _ => unreachable!(),
        }
    }
}

impl State {
    pub fn wlr_toplevel(&self, app_id: &str) -> Option<&(ZwlrForeignToplevelHandleV1, ForeignToplevel)> {
        self.wlr_toplevels
            .iter()
            .find(|(_, t)| !t.closed && t.app_id == app_id)
    }

    pub fn ext_toplevel(&self, app_id: &str) -> Option<&(ExtForeignToplevelHandleV1, ForeignToplevel)> {
        self.ext_toplevels
            .iter()
            .find(|(_, t)| !t.closed && t.app_id == app_id)
    }
}

impl Dispatch<ZwlrForeignToplevelManagerV1, ()> for State {
    fn event(
        state: &mut Self,
        _proxy: &ZwlrForeignToplevelManagerV1,
        event: zwlr_foreign_toplevel_manager_v1::Event,
        _data: &(),
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
    ) {
        match event {
            zwlr_foreign_toplevel_manager_v1::Event::Toplevel { toplevel } => {
                state.wlr_toplevels.push((toplevel, ForeignToplevel::default()));
            }
            zwlr_foreign_toplevel_manager_v1::Event::Finished => (),
            _ => unreachable!(),
        }
    }

    wayland_client::event_created_child!(State, ZwlrForeignToplevelManagerV1, [
        zwlr_foreign_toplevel_manager_v1::EVT_TOPLEVEL_OPCODE => (ZwlrForeignToplevelHandleV1, ()),
    ]);
}

impl Dispatch<ZwlrForeignToplevelHandleV1, ()> for State {
    fn event(
        state: &mut Self,
        proxy: &ZwlrForeignToplevelHandleV1,
        event: zwlr_foreign_toplevel_handle_v1::Event,
        _data: &(),
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
    ) {
        let Some((_, t)) = state.wlr_toplevels.iter_mut().find(|(h, _)| h == proxy) else {
            return;
        };
        match event {
            zwlr_foreign_toplevel_handle_v1::Event::Title { title } => t.pending().title = title,
            zwlr_foreign_toplevel_handle_v1::Event::AppId { app_id } => t.pending().app_id = app_id,
            zwlr_foreign_toplevel_handle_v1::Event::State { state } => {
                t.pending().states = state
                    .as_chunks::<4>()
                    .0
                    .iter()
                    .map(|c| u32::from_ne_bytes(*c))
                    .collect();
            }
            zwlr_foreign_toplevel_handle_v1::Event::OutputEnter { .. } => t.pending().outputs += 1,
            zwlr_foreign_toplevel_handle_v1::Event::OutputLeave { .. } => {
                let p = t.pending();
                p.outputs = p.outputs.saturating_sub(1);
            }
            zwlr_foreign_toplevel_handle_v1::Event::Done => t.done(),
            zwlr_foreign_toplevel_handle_v1::Event::Closed => t.closed = true,
            zwlr_foreign_toplevel_handle_v1::Event::Parent { .. } => (),
            _ => unreachable!(),
        }
    }
}

impl Dispatch<ExtForeignToplevelListV1, ()> for State {
    fn event(
        state: &mut Self,
        _proxy: &ExtForeignToplevelListV1,
        event: ext_foreign_toplevel_list_v1::Event,
        _data: &(),
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
    ) {
        match event {
            ext_foreign_toplevel_list_v1::Event::Toplevel { toplevel } => {
                state.ext_toplevels.push((toplevel, ForeignToplevel::default()));
            }
            ext_foreign_toplevel_list_v1::Event::Finished => (),
            _ => unreachable!(),
        }
    }

    wayland_client::event_created_child!(State, ExtForeignToplevelListV1, [
        ext_foreign_toplevel_list_v1::EVT_TOPLEVEL_OPCODE => (ExtForeignToplevelHandleV1, ()),
    ]);
}

impl Dispatch<ExtForeignToplevelHandleV1, ()> for State {
    fn event(
        state: &mut Self,
        proxy: &ExtForeignToplevelHandleV1,
        event: ext_foreign_toplevel_handle_v1::Event,
        _data: &(),
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
    ) {
        let Some((_, t)) = state.ext_toplevels.iter_mut().find(|(h, _)| h == proxy) else {
            return;
        };
        match event {
            ext_foreign_toplevel_handle_v1::Event::Identifier { identifier } => {
                t.pending().identifier = identifier
            }
            ext_foreign_toplevel_handle_v1::Event::Title { title } => t.pending().title = title,
            ext_foreign_toplevel_handle_v1::Event::AppId { app_id } => t.pending().app_id = app_id,
            ext_foreign_toplevel_handle_v1::Event::Done => t.done(),
            ext_foreign_toplevel_handle_v1::Event::Closed => t.closed = true,
            _ => unreachable!(),
        }
    }
}

impl State {
    /// Live (not removed) workspaces as (handle, state), in announcement order.
    pub fn live_workspaces(&self) -> Vec<(ExtWorkspaceHandleV1, WsHandle)> {
        self.ws_handles
            .iter()
            .filter(|(_, w)| !w.removed)
            .cloned()
            .collect()
    }

    pub fn live_ws_groups(&self) -> Vec<(ExtWorkspaceGroupHandleV1, WsGroup)> {
        self.ws_groups
            .iter()
            .filter(|(_, g)| !g.removed)
            .cloned()
            .collect()
    }

    pub fn workspace_named(&self, name: &str) -> Option<(ExtWorkspaceHandleV1, WsHandle)> {
        self.live_workspaces().into_iter().find(|(_, w)| w.name == name)
    }
}

impl Dispatch<ExtWorkspaceManagerV1, ()> for State {
    fn event(
        state: &mut Self,
        _proxy: &ExtWorkspaceManagerV1,
        event: ext_workspace_manager_v1::Event,
        _data: &(),
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
    ) {
        match event {
            ext_workspace_manager_v1::Event::WorkspaceGroup { workspace_group } => {
                state.ws_groups.push((workspace_group, WsGroup::default()));
            }
            ext_workspace_manager_v1::Event::Workspace { workspace } => {
                state.ws_handles.push((workspace, WsHandle::default()));
            }
            ext_workspace_manager_v1::Event::Done => state.ws_done_count += 1,
            ext_workspace_manager_v1::Event::Finished => (),
            _ => unreachable!(),
        }
    }

    wayland_client::event_created_child!(State, ExtWorkspaceManagerV1, [
        ext_workspace_manager_v1::EVT_WORKSPACE_GROUP_OPCODE => (ExtWorkspaceGroupHandleV1, ()),
        ext_workspace_manager_v1::EVT_WORKSPACE_OPCODE => (ExtWorkspaceHandleV1, ()),
    ]);
}

impl Dispatch<ExtWorkspaceGroupHandleV1, ()> for State {
    fn event(
        state: &mut Self,
        proxy: &ExtWorkspaceGroupHandleV1,
        event: ext_workspace_group_handle_v1::Event,
        _data: &(),
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
    ) {
        let Some((_, g)) = state.ws_groups.iter_mut().find(|(h, _)| h == proxy) else {
            return;
        };
        match event {
            ext_workspace_group_handle_v1::Event::Capabilities { .. } => (),
            ext_workspace_group_handle_v1::Event::OutputEnter { output } => g.outputs.push(output),
            ext_workspace_group_handle_v1::Event::OutputLeave { output } => {
                g.outputs.retain(|o| *o != output)
            }
            ext_workspace_group_handle_v1::Event::WorkspaceEnter { workspace } => {
                g.workspaces.push(workspace)
            }
            ext_workspace_group_handle_v1::Event::WorkspaceLeave { workspace } => {
                g.workspaces.retain(|w| *w != workspace)
            }
            ext_workspace_group_handle_v1::Event::Removed => g.removed = true,
            _ => unreachable!(),
        }
    }
}

impl Dispatch<ExtWorkspaceHandleV1, ()> for State {
    fn event(
        state: &mut Self,
        proxy: &ExtWorkspaceHandleV1,
        event: ext_workspace_handle_v1::Event,
        _data: &(),
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
    ) {
        let Some((_, w)) = state.ws_handles.iter_mut().find(|(h, _)| h == proxy) else {
            return;
        };
        match event {
            ext_workspace_handle_v1::Event::Id { id } => w.id = Some(id),
            ext_workspace_handle_v1::Event::Name { name } => w.name = name,
            ext_workspace_handle_v1::Event::Coordinates { coordinates } => {
                w.coordinates = coordinates
                    .as_chunks::<4>()
                    .0
                    .iter()
                    .map(|c| u32::from_ne_bytes(*c))
                    .collect();
            }
            ext_workspace_handle_v1::Event::State { state } => w.state = state.into(),
            ext_workspace_handle_v1::Event::Capabilities { capabilities } => {
                w.capabilities = capabilities.into()
            }
            ext_workspace_handle_v1::Event::Removed => w.removed = true,
            _ => unreachable!(),
        }
    }
}

impl State {
    pub fn get_gamma_control(&mut self, output: &WlOutput) -> ZwlrGammaControlV1 {
        let control = self
            .gamma_manager
            .as_ref()
            .unwrap()
            .get_gamma_control(output, &self.qh, ());
        self.gamma_controls.push((control.clone(), None, false));
        control
    }

    /// (gamma_size, failed) for a control.
    pub fn gamma_status(&self, control: &ZwlrGammaControlV1) -> (Option<u32>, bool) {
        let (_, size, failed) = self.gamma_controls.iter().find(|(c, _, _)| c == control).unwrap();
        (*size, *failed)
    }
}

/// Send a ramp of raw u16 values to a gamma control through a memfd.
pub fn send_gamma(control: &ZwlrGammaControlV1, ramp: &[u16]) {
    use std::io::{Seek, Write};
    use std::os::fd::{AsFd, FromRawFd};
    // SAFETY: memfd_create returns a new owned fd or -1.
    let fd = unsafe { libc::memfd_create(c"hecate-gamma".as_ptr(), libc::MFD_CLOEXEC) };
    assert!(fd >= 0);
    let mut file = unsafe { std::fs::File::from_raw_fd(fd) };
    let bytes: Vec<u8> = ramp.iter().flat_map(|v| v.to_ne_bytes()).collect();
    file.write_all(&bytes).unwrap();
    file.rewind().unwrap();
    control.set_gamma(file.as_fd());
}

wayland_client::delegate_noop!(State: ignore ZwlrGammaControlManagerV1);

impl Dispatch<ZwlrGammaControlV1, ()> for State {
    fn event(
        state: &mut Self,
        proxy: &ZwlrGammaControlV1,
        event: zwlr_gamma_control_v1::Event,
        _data: &(),
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
    ) {
        let Some(entry) = state.gamma_controls.iter_mut().find(|(c, _, _)| c == proxy) else {
            return;
        };
        match event {
            zwlr_gamma_control_v1::Event::GammaSize { size } => entry.1 = Some(size),
            zwlr_gamma_control_v1::Event::Failed => entry.2 = true,
            _ => unreachable!(),
        }
    }
}

impl State {
    pub fn head(&self, name: &str) -> (ZwlrOutputHeadV1, Head) {
        self.heads
            .iter()
            .find(|(_, h)| !h.finished && h.name == name)
            .cloned()
            .unwrap_or_else(|| panic!("no head {name}"))
    }

    pub fn head_mode(&self, mode: &ZwlrOutputModeV1) -> HeadMode {
        self.head_modes[mode]
    }

    /// Start a configuration at the last received serial.
    pub fn create_output_configuration(&mut self) -> ZwlrOutputConfigurationV1 {
        let serial = self.output_serial.expect("no output-management serial yet");
        let conf = self
            .output_manager
            .as_ref()
            .unwrap()
            .create_configuration(serial, &self.qh, ());
        self.output_confs.insert(conf.clone(), ConfResult::Pending);
        conf
    }
}

impl Dispatch<ZwlrOutputManagerV1, ()> for State {
    fn event(
        state: &mut Self,
        _proxy: &ZwlrOutputManagerV1,
        event: zwlr_output_manager_v1::Event,
        _data: &(),
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
    ) {
        match event {
            zwlr_output_manager_v1::Event::Head { head } => state.heads.push((head, Head::default())),
            zwlr_output_manager_v1::Event::Done { serial } => state.output_serial = Some(serial),
            zwlr_output_manager_v1::Event::Finished => (),
            _ => unreachable!(),
        }
    }

    wayland_client::event_created_child!(State, ZwlrOutputManagerV1, [
        zwlr_output_manager_v1::EVT_HEAD_OPCODE => (ZwlrOutputHeadV1, ()),
    ]);
}

impl Dispatch<ZwlrOutputHeadV1, ()> for State {
    fn event(
        state: &mut Self,
        proxy: &ZwlrOutputHeadV1,
        event: zwlr_output_head_v1::Event,
        _data: &(),
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
    ) {
        if let zwlr_output_head_v1::Event::Mode { mode } = &event {
            state.head_modes.insert(mode.clone(), HeadMode::default());
        }
        let Some((_, h)) = state.heads.iter_mut().find(|(p, _)| p == proxy) else {
            return;
        };
        match event {
            zwlr_output_head_v1::Event::Name { name } => h.name = name,
            zwlr_output_head_v1::Event::Mode { mode } => h.modes.push(mode),
            zwlr_output_head_v1::Event::Enabled { enabled } => h.enabled = enabled != 0,
            zwlr_output_head_v1::Event::CurrentMode { mode } => h.current_mode = Some(mode),
            zwlr_output_head_v1::Event::Position { x, y } => h.position = (x, y),
            zwlr_output_head_v1::Event::Scale { scale } => h.scale = scale,
            zwlr_output_head_v1::Event::Transform { transform } => {
                h.transform = transform.into_result().map(|t| t as i32).unwrap_or(-1)
            }
            zwlr_output_head_v1::Event::AdaptiveSync { state } => {
                h.adaptive_sync = state
                    .into_result()
                    .is_ok_and(|s| s == zwlr_output_head_v1::AdaptiveSyncState::Enabled)
            }
            zwlr_output_head_v1::Event::Finished => h.finished = true,
            _ => (),
        }
    }

    wayland_client::event_created_child!(State, ZwlrOutputHeadV1, [
        zwlr_output_head_v1::EVT_MODE_OPCODE => (ZwlrOutputModeV1, ()),
    ]);
}

impl Dispatch<ZwlrOutputModeV1, ()> for State {
    fn event(
        state: &mut Self,
        proxy: &ZwlrOutputModeV1,
        event: zwlr_output_mode_v1::Event,
        _data: &(),
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
    ) {
        let m = state.head_modes.entry(proxy.clone()).or_default();
        match event {
            zwlr_output_mode_v1::Event::Size { width, height } => m.size = (width, height),
            zwlr_output_mode_v1::Event::Refresh { refresh } => m.refresh = refresh,
            zwlr_output_mode_v1::Event::Preferred => m.preferred = true,
            zwlr_output_mode_v1::Event::Finished => (),
            _ => unreachable!(),
        }
    }
}

impl Dispatch<ZwlrOutputConfigurationV1, ()> for State {
    fn event(
        state: &mut Self,
        proxy: &ZwlrOutputConfigurationV1,
        event: zwlr_output_configuration_v1::Event,
        _data: &(),
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
    ) {
        let result = match event {
            zwlr_output_configuration_v1::Event::Succeeded => ConfResult::Succeeded,
            zwlr_output_configuration_v1::Event::Failed => ConfResult::Failed,
            zwlr_output_configuration_v1::Event::Cancelled => ConfResult::Cancelled,
            _ => unreachable!(),
        };
        state.output_confs.insert(proxy.clone(), result);
    }
}

wayland_client::delegate_noop!(State: ignore ZwlrOutputConfigurationHeadV1);

impl State {
    pub fn get_output_power(&mut self, output: &WlOutput) -> ZwlrOutputPowerV1 {
        let c = self
            .power_manager
            .as_ref()
            .unwrap()
            .get_output_power(output, &self.qh, ());
        self.power_controls.push((c.clone(), Vec::new(), false));
        c
    }

    /// (modes received, failed)
    pub fn power_status(&self, c: &ZwlrOutputPowerV1) -> (Vec<zwlr_output_power_v1::Mode>, bool) {
        let (_, modes, failed) = self.power_controls.iter().find(|(x, _, _)| x == c).unwrap();
        (modes.clone(), *failed)
    }
}

wayland_client::delegate_noop!(State: ignore ZwlrOutputPowerManagerV1);

impl Dispatch<ZwlrOutputPowerV1, ()> for State {
    fn event(
        state: &mut Self,
        proxy: &ZwlrOutputPowerV1,
        event: zwlr_output_power_v1::Event,
        _data: &(),
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
    ) {
        let Some(entry) = state.power_controls.iter_mut().find(|(c, _, _)| c == proxy) else {
            return;
        };
        match event {
            zwlr_output_power_v1::Event::Mode { mode } => entry.1.push(mode.into_result().unwrap()),
            zwlr_output_power_v1::Event::Failed => entry.2 = true,
            _ => unreachable!(),
        }
    }
}

impl State {
    pub fn capture_output(&mut self, output: &WlOutput, cursor: bool) -> ZwlrScreencopyFrameV1 {
        let frame =
            self.screencopy_manager
                .as_ref()
                .unwrap()
                .capture_output(cursor as i32, output, &self.qh, ());
        self.screencopy_frames.push((frame.clone(), CopyFrame::default()));
        frame
    }

    pub fn capture_region(
        &mut self,
        output: &WlOutput,
        x: i32,
        y: i32,
        w: i32,
        h: i32,
    ) -> ZwlrScreencopyFrameV1 {
        let frame = self.screencopy_manager.as_ref().unwrap().capture_output_region(
            0,
            output,
            x,
            y,
            w,
            h,
            &self.qh,
            (),
        );
        self.screencopy_frames.push((frame.clone(), CopyFrame::default()));
        frame
    }

    pub fn copy_frame(&self, frame: &ZwlrScreencopyFrameV1) -> CopyFrame {
        self.screencopy_frames
            .iter()
            .find(|(f, _)| f == frame)
            .unwrap()
            .1
            .clone()
    }

    /// An XRGB8888 shm buffer matching what the compositor asked for.
    pub fn capture_buffer(&self, frame: &ZwlrScreencopyFrameV1) -> CaptureBuffer {
        let (_, w, h, stride) = self.copy_frame(frame).shm.expect("no buffer event");
        assert_eq!(stride, w * 4);
        CaptureBuffer::new(self.shm.as_ref().unwrap(), &self.qh, w as i32, h as i32)
    }
}

wayland_client::delegate_noop!(State: ignore ZwlrScreencopyManagerV1);

impl Dispatch<ZwlrScreencopyFrameV1, ()> for State {
    fn event(
        state: &mut Self,
        proxy: &ZwlrScreencopyFrameV1,
        event: zwlr_screencopy_frame_v1::Event,
        _data: &(),
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
    ) {
        let Some((_, f)) = state.screencopy_frames.iter_mut().find(|(p, _)| p == proxy) else {
            return;
        };
        match event {
            zwlr_screencopy_frame_v1::Event::Buffer {
                format,
                width,
                height,
                stride,
            } => f.shm = Some((format.into(), width, height, stride)),
            zwlr_screencopy_frame_v1::Event::BufferDone => f.buffer_done = true,
            zwlr_screencopy_frame_v1::Event::Damage { x, y, width, height } => {
                f.damage.push((x, y, width, height))
            }
            zwlr_screencopy_frame_v1::Event::Ready { .. } => f.ready = true,
            zwlr_screencopy_frame_v1::Event::Failed => f.failed = true,
            _ => (),
        }
    }
}

impl State {
    /// Start an ext-image-copy-capture session on an output.
    pub fn capture_session_output(&mut self, output: &WlOutput) -> ExtImageCopyCaptureSessionV1 {
        let source = self
            .output_source_manager
            .as_ref()
            .unwrap()
            .create_source(output, &self.qh, ());
        self.capture_session(&source)
    }

    /// Start an ext-image-copy-capture session on a toplevel from the ext list.
    pub fn capture_session_toplevel(
        &mut self,
        handle: &ExtForeignToplevelHandleV1,
    ) -> ExtImageCopyCaptureSessionV1 {
        let source = self
            .toplevel_source_manager
            .as_ref()
            .unwrap()
            .create_source(handle, &self.qh, ());
        self.capture_session(&source)
    }

    fn capture_session(&mut self, source: &ExtImageCaptureSourceV1) -> ExtImageCopyCaptureSessionV1 {
        let session = self.copy_capture_manager.as_ref().unwrap().create_session(
            source,
            ext_image_copy_capture_manager_v1::Options::empty(),
            &self.qh,
            (),
        );
        self.capture_sessions
            .push((session.clone(), CaptureSession::default()));
        session
    }

    pub fn capture_session_state(&self, s: &ExtImageCopyCaptureSessionV1) -> CaptureSession {
        self.capture_sessions
            .iter()
            .find(|(x, _)| x == s)
            .unwrap()
            .1
            .clone()
    }

    /// An XRGB8888 shm buffer of the given size to capture into.
    pub fn new_capture_buffer(&self, w: i32, h: i32) -> CaptureBuffer {
        CaptureBuffer::new(self.shm.as_ref().unwrap(), &self.qh, w, h)
    }

    /// Create a frame into `buffer` and request capture.
    pub fn capture_frame(
        &mut self,
        s: &ExtImageCopyCaptureSessionV1,
        buffer: &CaptureBuffer,
    ) -> ExtImageCopyCaptureFrameV1 {
        self.capture_frame_with_damage(s, buffer, (0, 0, buffer.width, buffer.height))
    }

    /// Like `capture_frame`, with the damage rectangle the client reports.
    pub fn capture_frame_with_damage(
        &mut self,
        s: &ExtImageCopyCaptureSessionV1,
        buffer: &CaptureBuffer,
        damage: (i32, i32, i32, i32),
    ) -> ExtImageCopyCaptureFrameV1 {
        let frame = s.create_frame(&self.qh, ());
        frame.attach_buffer(&buffer.buffer);
        frame.damage_buffer(damage.0, damage.1, damage.2, damage.3);
        frame.capture();
        self.capture_frames.push((frame.clone(), CopyFrame::default()));
        frame
    }

    /// A cursor session on `source` for this client's pointer, and its capture session.
    pub fn capture_cursor(
        &mut self,
        source: &ExtImageCaptureSourceV1,
    ) -> (ExtImageCopyCaptureCursorSessionV1, ExtImageCopyCaptureSessionV1) {
        let pointer = self
            .seats
            .values()
            .find_map(|s| s.pointer.clone())
            .expect("a wl_pointer");
        let cursor = self
            .copy_capture_manager
            .as_ref()
            .unwrap()
            .create_pointer_cursor_session(source, &pointer, &self.qh, ());
        let session = cursor.get_capture_session(&self.qh, ());
        self.cursor_sessions
            .push((cursor.clone(), CursorSessionEvents::default()));
        self.capture_sessions
            .push((session.clone(), CaptureSession::default()));
        (cursor, session)
    }

    pub fn output_capture_source(&self, output: &WlOutput) -> ExtImageCaptureSourceV1 {
        self.output_source_manager
            .as_ref()
            .unwrap()
            .create_source(output, &self.qh, ())
    }

    pub fn toplevel_capture_source(&self, handle: &ExtForeignToplevelHandleV1) -> ExtImageCaptureSourceV1 {
        self.toplevel_source_manager
            .as_ref()
            .unwrap()
            .create_source(handle, &self.qh, ())
    }

    pub fn cursor_events(&self, c: &ExtImageCopyCaptureCursorSessionV1) -> CursorSessionEvents {
        self.cursor_sessions
            .iter()
            .find(|(x, _)| x == c)
            .unwrap()
            .1
            .clone()
    }

    /// Ask for a frame callback on `surface` and commit.
    pub fn frame_callback(&self, surface: &WlSurface) -> Arc<SyncData> {
        let data = Arc::new(SyncData::default());
        surface.frame(&self.qh, data.clone());
        surface.commit();
        data
    }

    pub fn capture_frame_state(&self, f: &ExtImageCopyCaptureFrameV1) -> CopyFrame {
        self.capture_frames
            .iter()
            .find(|(x, _)| x == f)
            .unwrap()
            .1
            .clone()
    }
}

wayland_client::delegate_noop!(State: ignore ExtOutputImageCaptureSourceManagerV1);
wayland_client::delegate_noop!(State: ignore ExtForeignToplevelImageCaptureSourceManagerV1);
wayland_client::delegate_noop!(State: ignore ExtImageCaptureSourceV1);
wayland_client::delegate_noop!(State: ignore ExtImageCopyCaptureManagerV1);

impl Dispatch<ExtImageCopyCaptureSessionV1, ()> for State {
    fn event(
        state: &mut Self,
        proxy: &ExtImageCopyCaptureSessionV1,
        event: ext_image_copy_capture_session_v1::Event,
        _data: &(),
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
    ) {
        let Some((_, s)) = state.capture_sessions.iter_mut().find(|(p, _)| p == proxy) else {
            return;
        };
        match event {
            ext_image_copy_capture_session_v1::Event::BufferSize { width, height } => {
                s.buffer_size = Some((width, height))
            }
            ext_image_copy_capture_session_v1::Event::ShmFormat { format } => {
                s.shm_formats.push(format.into())
            }
            ext_image_copy_capture_session_v1::Event::Done => s.done += 1,
            ext_image_copy_capture_session_v1::Event::Stopped => s.stopped = true,
            _ => (),
        }
    }
}

impl Dispatch<ExtImageCopyCaptureCursorSessionV1, ()> for State {
    fn event(
        state: &mut Self,
        proxy: &ExtImageCopyCaptureCursorSessionV1,
        event: ext_image_copy_capture_cursor_session_v1::Event,
        _data: &(),
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
    ) {
        let Some((_, c)) = state.cursor_sessions.iter_mut().find(|(p, _)| p == proxy) else {
            return;
        };
        match event {
            ext_image_copy_capture_cursor_session_v1::Event::Enter => c.entered += 1,
            ext_image_copy_capture_cursor_session_v1::Event::Leave => {
                c.left += 1;
                c.position = None;
            }
            ext_image_copy_capture_cursor_session_v1::Event::Position { x, y } => c.position = Some((x, y)),
            ext_image_copy_capture_cursor_session_v1::Event::Hotspot { x, y } => c.hotspot = Some((x, y)),
            _ => (),
        }
    }
}

impl Dispatch<ExtImageCopyCaptureFrameV1, ()> for State {
    fn event(
        state: &mut Self,
        proxy: &ExtImageCopyCaptureFrameV1,
        event: ext_image_copy_capture_frame_v1::Event,
        _data: &(),
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
    ) {
        let Some((_, f)) = state.capture_frames.iter_mut().find(|(p, _)| p == proxy) else {
            return;
        };
        match event {
            ext_image_copy_capture_frame_v1::Event::Damage { x, y, width, height } => {
                f.damage.push((x as u32, y as u32, width as u32, height as u32))
            }
            ext_image_copy_capture_frame_v1::Event::Ready => f.ready = true,
            ext_image_copy_capture_frame_v1::Event::Failed { .. } => f.failed = true,
            _ => (),
        }
    }
}

impl State {
    /// A focus grab whitelisting `surfaces`, committed.
    pub fn focus_grab(&self, surfaces: &[&WlSurface]) -> HyprlandFocusGrabV1 {
        let grab = self
            .focus_grab_manager
            .as_ref()
            .unwrap()
            .create_grab(&self.qh, ());
        for s in surfaces {
            grab.add_surface(s);
        }
        grab.commit();
        grab
    }
}

wayland_client::delegate_noop!(State: ignore HyprlandFocusGrabManagerV1);

impl Dispatch<HyprlandFocusGrabV1, ()> for State {
    fn event(
        state: &mut Self,
        proxy: &HyprlandFocusGrabV1,
        event: hyprland_focus_grab_v1::Event,
        _data: &(),
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
    ) {
        match event {
            hyprland_focus_grab_v1::Event::Cleared => state.focus_grabs_cleared.push(proxy.clone()),
        }
    }
}

wayland_client::delegate_noop!(State: ignore XdgSessionManagerV1);

impl Dispatch<XdgSessionV1, ()> for State {
    fn event(
        state: &mut Self,
        proxy: &XdgSessionV1,
        event: xdg_session_v1::Event,
        _data: &(),
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
    ) {
        state.session_events.push((proxy.clone(), event));
    }
}

impl Dispatch<XdgToplevelSessionV1, ()> for State {
    fn event(
        state: &mut Self,
        proxy: &XdgToplevelSessionV1,
        _event: xdg_toplevel_session_v1::Event,
        _data: &(),
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
    ) {
        // With how many configures were there by then.
        let configures = state.windows.iter().map(|w| w.configures_received.len()).sum();
        state.toplevels_restored.push((proxy.clone(), configures));
    }
}

wayland_client::delegate_noop!(State: ignore WpTearingControlManagerV1);
wayland_client::delegate_noop!(State: ignore ExtBackgroundEffectSurfaceV1);
wayland_client::delegate_noop!(State: ignore wayland_client::protocol::wl_region::WlRegion);

impl Dispatch<ExtBackgroundEffectManagerV1, ()> for State {
    fn event(
        state: &mut Self,
        _proxy: &ExtBackgroundEffectManagerV1,
        event: ext_background_effect_manager_v1::Event,
        _data: &(),
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
    ) {
        if let ext_background_effect_manager_v1::Event::Capabilities { flags } = event {
            state.background_effect_caps = Some(u32::from(flags));
        }
    }
}

impl State {
    /// Ask for blur behind `rects` (surface-local x, y, w, h) of a surface; None clears it.
    /// Takes effect on the surface's next commit.
    pub fn set_blur_region(
        &self,
        surface: &WlSurface,
        rects: Option<&[(i32, i32, i32, i32)]>,
    ) -> ExtBackgroundEffectSurfaceV1 {
        let effect = self
            .background_effect_manager
            .as_ref()
            .unwrap()
            .get_background_effect(surface, &self.qh, ());
        let region = rects.map(|rects| {
            let region = self.compositor.as_ref().unwrap().create_region(&self.qh, ());
            for &(x, y, w, h) in rects {
                region.add(x, y, w, h);
            }
            region
        });
        effect.set_blur_region(region.as_ref());
        effect
    }
}
wayland_client::delegate_noop!(State: ignore WpTearingControlV1);
wayland_client::delegate_noop!(State: ignore WpContentTypeManagerV1);
wayland_client::delegate_noop!(State: ignore WpContentTypeV1);

wayland_client::delegate_noop!(State: ignore WpFifoManagerV1);
wayland_client::delegate_noop!(State: ignore WpFifoV1);
wayland_client::delegate_noop!(State: ignore WpCommitTimingManagerV1);
wayland_client::delegate_noop!(State: ignore WpCommitTimerV1);

wayland_client::delegate_noop!(State: ignore ExtSessionLockManagerV1);

impl Dispatch<ExtSessionLockV1, ()> for State {
    fn event(
        state: &mut Self,
        _: &ExtSessionLockV1,
        event: ext_session_lock_v1::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        match event {
            ext_session_lock_v1::Event::Locked => state.session_locked = true,
            ext_session_lock_v1::Event::Finished => state.session_locked = false,
            _ => {}
        }
    }
}

impl Dispatch<ExtSessionLockSurfaceV1, ()> for State {
    fn event(
        state: &mut Self,
        lock_surface: &ExtSessionLockSurfaceV1,
        event: ext_session_lock_surface_v1::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let ext_session_lock_surface_v1::Event::Configure { serial, .. } = event {
            lock_surface.ack_configure(serial);
            if let Some((_, surface, _)) = state.lock_surfaces.iter().find(|(l, ..)| l == lock_surface) {
                surface.commit();
            }
        }
    }
}
