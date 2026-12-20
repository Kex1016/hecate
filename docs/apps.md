# Native apps: Scribe, Wisp, Ley, Scry

Four iced apps drawn with haiiro-iced. Each is a normal xdg toplevel with a desktop entry and a
pad layout. They share code rather than copying it: `hecate-keys` for keys, `hecate-preview` for
previews, `hecate-sysinfo` for numbers, and the shell's services for networking and Bluetooth.
The full plan is part 10 of cakeos `docs/plans/hecate-portal.md`.

Each app that has a widget can also be placed in another app. Scribe's editor widget and Scry's
viewer widget are the ones Satchel uses for its previews.

## Scribe: the text editor (`crates/hecate-scribe`)

The library is the **editor widget**: a buffer with syntax highlighting, find, selection, and two
modes. Edit mode uses modal keys (the file manager's). Read-only mode is for previews and the file
chooser. The `hecate-scribe` app wraps it with tabs, a prompt line and saving.

```text
hecate-scribe [FILE[:LINE[:COL]]]...
```

- Its own keys are read between the widget's defaults and your `keymap.toml`, so a user file can
  still change any of them. Examples: `t` a new draft tab, `1`–`9` switch tabs, `Ctrl+w` closes a
  tab, `Ctrl+q` quits, `g e` goes to the line the last check marked, `g s` opens the CakeOS source
  that writes the file.
- Files that need root are saved through `hecate-scribe-helper`, which keeps the path check
  through one descriptor.
- A file in the Nix store opens read-only.

## Wisp: the process monitor (`crates/hecate-wisp`)

Wisp shows the machine's load and its processes. It has two pages, Overview (the numbers, from
`hecate-sysinfo`) and Processes (a list, a tree by parent, or a tree by unit, sorted and filtered).

- Keys are yazi-style, in `default.toml` (`q` quits, `1`/`2` change page, `j`/`k` or arrows
  move, `/` filters, `Space` marks, `t` changes the list mode). Your own go in
  `~/.config/hecate-wisp/keymap.toml`.
- Signals and priority go through `hecate-wisp-helper` where the caller is not allowed to do them
  itself, which asks polkit for the password.
- Game Mode overlay: `wisp toggle` puts a compact view in a corner of the focused output, and the
  pad menu has a Wisp page. It is off by default. Settings are `~/.config/hecate-wisp/config.toml`
  (`[overlay] corner`, `processes`), shared with the app. Details are in [shell.md](shell.md).

## Ley: network and Bluetooth (settings pages)

Ley is not a separate app. It is two pages of the settings app in the shell, Settings › network
and Settings › bluetooth. They use the shell's NetworkManager and BlueZ services, so the quick
panel's Wi-Fi and Bluetooth lists and the full pages share one code path.

- Network: Wi-Fi scan, connect (WPA2/3 personal and 802.1X enterprise), hidden networks, forget,
  share as a QR code. Saved connections: autoconnect, priority, metered, MAC randomisation, IPv4 and
  IPv6, DNS, routes, proxy. VPNs: Tailscale, WireGuard and OpenVPN.
- Bluetooth: pairing. The pairing agent never accepts a request on its own; the person confirms
  each one.
- Open it with `hecate-shell msg settings open network`, or from the "Network" desktop entry.
- On the pad, a dual-stick on-screen keyboard types a Wi-Fi password or a pairing code. It opens
  when a text field takes focus.

## Scry: the viewer (`crates/hecate-scry`)

The library is the **viewer widget**: one file shown by the right path, embeddable in any iced
app. The app is Scry's own window, with a gallery, media controls and MPRIS.

- Stills are decoded by `hecate-preview` and drawn natively, with zoom, pan, quarter turns,
  flips and a background.
- Animated and HDR images, video and audio go to libmpv (`hecate-mpv`). mpv is not started for a
  still it can draw, so the preview of a picture never starts it.
- In Satchel's preview, a video shows a poster frame and plays on `p`, and stops when focus moves.
- Usage: `hecate-scry [--script FILE] [PATH...]`. One file opens with its folder around it, a folder
  opens as the grid, several files open in the order given, and no path opens Pictures.
- Keys follow yazi's; `~` or F1 lists them. Settings: `~/.config/hecate-scry/hecate-scry.toml`,
  keys: `~/.config/hecate-scry/keymap.toml`. `d` trashes through `hecate-trash`.
