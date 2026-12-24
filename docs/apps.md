# Apps

The apps hecate's desktop ships and which one opens what. CakeOS sets these in
`cakeos.hecate.defaultApps` (see CakeOS's `modules/desktops/hecate/apps.nix`).

## Terminals

- **kitty** is the default terminal. Mod+Return, "open a terminal here" and xdg-terminal-exec open it.
- **Seance** (`hecate-seance`) is installed beside kitty and does not take over the defaults. Its
  settings are in [config.md](config.md#seances-own-settings) and in Settings › terminal
  ([shell.md](shell.md#terminal-seance)).

## Documents

- **Okular** is the default for PDF, EPUB, comics and DjVu.
- **Lectern** (`hecate-lectern`) is the PDF viewer. It opens PDF files only, and it is installed beside Okular,
  which stays the default. Its desktop entry is `hecate-lectern.desktop` ([shell.md](shell.md#document-viewer-lectern)).

To change a default, set the role in `gen/<config>.nix`:

```nix
cakeos.hecate.defaultApps.documentViewer = "hecate-lectern.desktop";
```

CakeOS also has `cakeos.hecate.portal.defaults.enable`, which moves the file manager, image, video and
audio defaults to hecate's own apps and makes Lectern the PDF default. It is off by default.
