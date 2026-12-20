# Portal and capture

hecate's portal backend and the services around it: Crossroads answers the desktop portals,
Lens captures the screen, Memento records it, and the shell holds the windows that ask a person
for a choice. The plan is cakeos `docs/plans/hecate-portal.md`; this page says what exists now.

## Crossroads (`crates/hecate-crossroads`)

hecate's xdg-desktop-portal backend, `org.freedesktop.impl.portal.desktop.hecate`. It is started
by D-Bus (its systemd user unit) when the portal frontend first asks for it. It draws nothing.
A question for the person (allow this app, which window to share, which app opens a file) goes to
the shell over its socket. When no shell answers, the request is refused (response 2), never
guessed at.

| Interface | Module | Needs the shell |
| --- | --- | --- |
| Settings | `settings` | no |
| Inhibit | `inhibit` | no |
| Notification | `notification` | its notification server |
| AppChooser | `app_chooser` | yes |
| Access | `access` | yes |
| ScreenCast | `screencast` | yes, unless a restore token says what to share |
| Screenshot | `screenshot` | interactive only |
| GlobalShortcuts | `global_shortcuts` | yes |
| Background | `background` | yes |
| Wallpaper | `wallpaper` | yes |
| RemoteDesktop | `remote_desktop` | yes, unless a restore token says what |
| InputCapture | `input_capture` | yes, once per app |
| Clipboard | `clipboard` | no |
| FileChooser | `file_chooser` | no: `hecate-satchel --portal` asks |

Besides those it serves three control interfaces the shell uses: `moe.haiiro.hecate.Crossroads1`
(the inhibitor list and the session-end steps of the session menu), `moe.haiiro.hecate.ScreenCasts1`
(running casts and remembered choices, for the bar and Lens) and `moe.haiiro.hecate.Shortcuts1`
(Settings › shortcuts).

The shell side of the questions is described in [shell.md](shell.md#portal-services-and-apps).

## Capture: Lens (`crates/hecate-lens`)

Lens is the capture library and its test CLI. It is a Wayland client of
`ext-image-copy-capture-v1`, which hecate serves for outputs and windows. It feeds a PipeWire
video source for an output, a window or a region, with DMA-BUF where the compositor and consumer
allow it and shared memory otherwise, paced to a frame cap, with the cursor hidden.

Everything that captures uses it: ScreenCast, Screenshot, the share picker, Memento and the Lens
panel (the shell's `lens` window). Lens's panel lists every live capture, including Crossroads'
casts, so a shared screen is never hidden from the person.

## Recording: Memento (`crates/hecate-memento`)

Memento is the screen recorder: Lens frames into GStreamer, with VA-API or x264 encoding and a
replay buffer kept in memory. Its CLI:

```text
hecate-memento record (--output NAME | --window ID | --region X,Y,WxH) [options]
hecate-memento replay --seconds N (--output NAME | …) [options]
hecate-memento probe
```

Codec choice is h264, h265 or av1, container mp4 or mkv, and quality small, balanced, high or
lossless. The shell's recorder service (`services/recorder`) runs it. Settings › recording owns
the defaults. `record.sh` and the wf-recorder path are being removed in favour of Memento.

## Idle and lock rules

The rules of plan part 3 live in the shell's `services/idle/` and `panels/lock/{idle,sleep}.rs`.
Pad activity, logind idle inhibitors, Game Mode, portal Inhibit requests and an active capture
all decide whether the screen goes off. A sleep never leaves the session unlocked.

## Removable drives and the clipboard

- Drives: the shell's udisks service lists removable drives and mounts them. The drives UI
  (toast, device list, LUKS dialog) is in `panels/devices`.
- Clipboard history: Reliquary (Mod+V) is the shell's clipboard panel, on the clipboard service
  (ext data-control). Entries a password manager marks as secret are skipped, and pinned entries come first.

## Display management: Orrery

Orrery is Settings › displays in the shell (`panels/settings/orrery.rs`). It applies a layout,
reverts it when the person does not confirm, and keeps profiles. Mirroring is the compositor's
output mirroring, which the shell configures.

## Testing

- `checks.vm-portal-services` (`nix/tests/portal-services.nix`) runs each portal through a real
  client on a virtual session. Subsets can be run with `HECATE_T1_STEPS=a,b`.
- The Lens and Memento CLIs can be run on their own on a headless compositor for a quick check.
