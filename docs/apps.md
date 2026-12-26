# Apps

The apps hecate's desktop ships and which one opens what. CakeOS sets these in
`cakeos.hecate.defaultApps` (see CakeOS's `modules/desktops/hecate/apps.nix`).

## Terminals

- **Seance** (`hecate-seance`) is the default terminal. Mod+Return, "open a terminal here" and
  xdg-terminal-exec open it. Its settings are in [config.md](config.md#seances-own-settings) and in Settings › terminal
  ([shell.md](shell.md#terminal-seance)).
- **foot** is the spare.

## Files, media and text

- **Satchel** (`hecate-satchel`) opens folders, archives and disc images.
- **Scry** (`hecate-scry`) opens pictures, video and audio. Playlists and web streams go to **mpv**.
- **Scribe** (`hecate-scribe`) opens text. `$EDITOR` is Neovim.
- **Wisp** (`hecate-wisp`) shows what is running.

## Documents

- **Lectern** (`hecate-lectern`) is the default for PDF, and opens nothing else. Its desktop entry is
  `hecate-lectern.desktop` ([shell.md](shell.md#document-viewer-lectern)).
- **Okular** opens EPUB, comics, DjVu and PostScript.

To change a default, set the role in `gen/<config>.nix`:

```nix
cakeos.hecate.defaultApps.documentViewer = "org.kde.okular.desktop";
```

Switching one of hecate's apps off brings back the app it replaced, for example
`cakeos.hecate.portal.satchel.enable = false` for Dolphin and Ark.
