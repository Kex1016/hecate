# Protocols

Every global hecate offers, by its interface name in the registry. A test
(`crates/hecate/src/tests/protocols.rs`) compares these tables with what a
client really sees, so adding or dropping a global means editing them.

- **Sandbox**: whether a sandboxed client (Flatpak, through
  security-context-v1) sees it. `no` keeps it from windows, screens and input
  that aren't its own.
- **Source**: `smithay` = the handler is Smithay's (`src/wayland/`), `own` =
  implemented here on top of the protocol crates (`crates/hecate/src/protocols/`).
- **Why**: QS = Quickshell-based shells and the bars and panels that bind the
  same set, G = gaming, D = general desktop and ecosystem tools.

## Core

| protocol | global | sandbox | source | why |
| --- | --- | --- | --- | --- |
| core | `wl_compositor`, `wl_subcompositor` | yes | smithay | everything |
| core | `wl_shm` | yes | smithay | buffers |
| core | `wl_seat`, `wl_output`, `wl_data_device_manager` | yes | smithay | input, outputs, clipboard, drag and drop |
| wl_fixes | `wl_fixes` | yes | smithay | lets clients destroy their registry |
| xdg-shell | `xdg_wm_base` | yes | smithay | all apps, popups |
| primary-selection-v1 | `zwp_primary_selection_device_manager_v1` | yes | smithay | middle-click paste |
| xdg-output-v1 | `zxdg_output_manager_v1` | yes | smithay | output names for clients |
| viewporter | `wp_viewporter` | yes | smithay | HiDPI, G (Wine Wayland) |
| fractional-scale-v1 | `wp_fractional_scale_manager_v1` | yes | smithay | HiDPI |
| presentation-time | `wp_presentation` | yes | smithay | G, video players |
| single-pixel-buffer-v1 | `wp_single_pixel_buffer_manager_v1` | yes | smithay | cheap solid surfaces |
| cursor-shape-v1 | `wp_cursor_shape_manager_v1` | yes | smithay | D |
| xdg-decoration-v1 | `zxdg_decoration_manager_v1` | yes | smithay | ask clients to drop CSD |
| KDE server decoration | `org_kde_kwin_server_decoration_manager` | yes | smithay | the same, for GTK |

## Shell

| protocol | global | sandbox | source | why |
| --- | --- | --- | --- | --- |
| wlr-layer-shell-v1 | `zwlr_layer_shell_v1` | no | smithay | bars, panels |
| wlr-foreign-toplevel-management-v1 | `zwlr_foreign_toplevel_manager_v1` | no | own | taskbars |
| ext-foreign-toplevel-list-v1 | `ext_foreign_toplevel_list_v1` | no | smithay | window lists, capture of windows |
| ext-workspace-v1 | `ext_workspace_manager_v1` | no | own | workspaces in bars |
| ext-image-capture-source-v1 | `ext_output_image_capture_source_manager_v1`, `ext_foreign_toplevel_image_capture_source_manager_v1` | no | smithay | screen sharing, screenshots |
| ext-image-copy-capture-v1 | `ext_image_copy_capture_manager_v1` | no | smithay | screen sharing, screenshots |
| wlr-screencopy-v1 | `zwlr_screencopy_manager_v1` | no | own | older capture tools |
| ext-session-lock-v1 | `ext_session_lock_manager_v1` | no | smithay | lock screens |
| ext-idle-notify-v1 | `ext_idle_notifier_v1` | yes | smithay | idle rules |
| idle-inhibit-v1 | `zwp_idle_inhibit_manager_v1` | yes | smithay | video, G |
| keyboard-shortcuts-inhibit-v1 | `zwp_keyboard_shortcuts_inhibit_manager_v1` | yes | smithay | VMs, G |
| ext-background-effect-v1 | `ext_background_effect_manager_v1` | yes | smithay | blur |
| hyprland-focus-grab-v1 | `hyprland_focus_grab_manager_v1` | no | own | QS popups |
| xdg-activation-v1 | `xdg_activation_v1` | yes | smithay | focus requests, notifications |
| wlr-data-control-v1 | `zwlr_data_control_manager_v1` | no | smithay | clipboard managers |
| ext-data-control-v1 | `ext_data_control_manager_v1` | no | smithay | clipboard managers |
| xdg-foreign-v2 | `zxdg_exporter_v2`, `zxdg_importer_v2` | yes | smithay | portal dialogs on the app's window |
| xdg-toplevel-icon-v1 | `xdg_toplevel_icon_manager_v1` | yes | smithay | the window's icon in Alt+Tab |
| xdg-session-management-v1 | `xdg_session_manager_v1` | yes | own | an app's windows come back where they were |
| xdg-toplevel-tag-v1 | `xdg_toplevel_tag_manager_v1` | yes | smithay | `tag` in window rules |
| xdg-dialog-v1 | `xdg_wm_dialog_v1` | yes | smithay | modal dialogs |
| xdg-system-bell-v1 | `xdg_system_bell_v1` | yes | smithay | the bell marks the window urgent |
| security-context-v1 | `wp_security_context_manager_v1` | no | smithay | Flatpak's sandbox, `sandbox_engine` in window rules |

- An icon given only by name (`set_name`) is not looked up: the compositor
  has no icon theme.
- A bell marks its window urgent unless that window has the focus or a rule
  gives it `ignore_focus_requests`. A bell without a surface does nothing.
- The modal hint of xdg-dialog is stored, and nothing acts on it yet.

## Outputs

| protocol | global | sandbox | source | why |
| --- | --- | --- | --- | --- |
| wlr-output-management-v1 | `zwlr_output_manager_v1` | no | own | wlr-randr, kanshi |
| wlr-output-power-management-v1 | `zwlr_output_power_manager_v1` | no | own | wlopm, idle display off |
| wlr-gamma-control-v1 | `zwlr_gamma_control_manager_v1` | no | own | wlsunset, gammastep |

## Gaming

| protocol | global | sandbox | source | why |
| --- | --- | --- | --- | --- |
| pointer-constraints-v1 | `zwp_pointer_constraints_v1` | yes | smithay | mouse look |
| relative-pointer-v1 | `zwp_relative_pointer_manager_v1` | yes | smithay | raw mouse motion |
| pointer-warp-v1 | `wp_pointer_warp_v1` | yes | smithay | cursor warps (Wine) |
| fifo-v1 | `wp_fifo_manager_v1` | yes | smithay | Vulkan FIFO pacing |
| commit-timing-v1 | `wp_commit_timing_manager_v1` | yes | smithay | frame pacing |
| tearing-control-v1 | `wp_tearing_control_manager_v1` | yes | own | async flips |
| content-type-v1 | `wp_content_type_manager_v1` | yes | smithay | the `game` hint |
| alpha-modifier-v1 | `wp_alpha_modifier_v1` | yes | smithay | fading a surface without redrawing it |

A pointer warp is refused unless it carries the serial of the last
`wl_pointer.enter`, stays on a visible part of the client's own surface, and
no lock or confinement of the pointer is in its way. A window that holds the
pointer by warping it is treated like one that locks it: `pointer_lock =
"deny"` in a window rule refuses its warps, and `gaming.release_pointer_lock`
(Mod+Escape) stops them until the next click in it.

X11 goes through xwayland-satellite, which is itself the Wayland server
for Xwayland. So xwayland-shell-v1 and xwayland-keyboard-grab-v1 are not
needed on our side; satellite forwards what X11 games need (pointer
constraints, relative pointer, dmabuf) as normal Wayland requests.

## Input

| protocol | global | sandbox | source | why |
| --- | --- | --- | --- | --- |
| pointer-gestures-v1 | `zwp_pointer_gestures_v1` | yes | smithay | touchpad gestures |
| tablet-v2 | `zwp_tablet_manager_v2` | yes | smithay | drawing tablets |
| text-input-v3 | `zwp_text_input_manager_v3` | yes | smithay | fcitx5, ibus |
| input-method-v2 | `zwp_input_method_manager_v2` | no | smithay | fcitx5, ibus |
| virtual-keyboard-v1 | `zwp_virtual_keyboard_manager_v1` | no | smithay | on-screen keyboards, wtype |
| wlr-virtual-pointer-v1 | `zwlr_virtual_pointer_manager_v1` | no | own | wlrctl, remote desktop |

A virtual pointer does nothing while the session is locked (what it held is
let go of when the lock comes on), can't click on a dialog that asks for
consent, and doesn't turn the monitors on.

## With hardware behind it

Offered only on a real session (dmabuf also in the nested window), and only
when the GPU and driver support it.

| protocol | global | sandbox | source | why |
| --- | --- | --- | --- | --- |
| linux-dmabuf-v1 | `zwp_linux_dmabuf_v1` | yes | smithay | GPU buffers |
| linux-drm-syncobj-v1 | `wp_linux_drm_syncobj_manager_v1` | yes | smithay | explicit sync, NVIDIA |
| drm-lease-v1 | `wp_drm_lease_device_v1` | yes | smithay | VR headsets |

## Not offered

- color-management-v1 (HDR; not in Smithay)
- xdg-foreign v1 (v2 replaced it)
- wlr-export-dmabuf (superseded by ext-image-copy-capture)
- wl_drm (legacy Mesa; only add if something breaks without it)
- hyprland-global-shortcuts, hyprland-toplevel-export, hyprland-surface,
  hyprland-toplevel-mapping, Hyprland/i3/Sway IPC emulation
- KDE/GNOME private protocols other than KDE's server decoration
