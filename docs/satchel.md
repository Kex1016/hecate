# Satchel: the file manager

Satchel (`crates/hecate-satchel`) is hecate's file manager. It is an iced app drawn with
haiiro-iced, in a normal window. It replaces Dolphin as the file manager once the trial (H1) and
the default decision (T2) are done. Dolphin stays installed until then.

The design rule: it feels like yazi (keyboard first, Miller columns, no toolbar, single-letter
keys with prefixed chords and a hint popup, prompts in a line at the bottom, tasks in a list), and
it can do what a Dolphin user would miss (copy with conflicts, pause and undo, archives, trash,
removable drives, remote shares, drag and drop). See plan part 8 in cakeos `docs/plans/hecate-portal.md`.

## Running it

```text
hecate-satchel [OPTIONS] [PATH]
```

- PATH is a folder to open, or a file to open its folder with the cursor on it. With no PATH it
  opens where the last session left its tabs, else at home. A running Satchel opens PATH in a new
  tab.
- `--chooser-file FILE`: opening files writes their paths to FILE and quits.
- `--cwd-file FILE`: the last folder is written to FILE on quit.
- `--portal`: the file chooser that Crossroads starts for the FileChooser portal. The question
  comes on stdin and the answer goes to stdout.
- `--new-window`: a window of its own.

Keys follow yazi's: `~` or F1 lists them. Settings are read from `~/.config/hecate/hecate-satchel.toml`,
keys from `~/.config/hecate/keymap.toml` (yazi's `keymap.toml` format, through `hecate-keys`). Mime
choices made in the app go to `~/.config/hecate-mimeapps.list`, because Home Manager owns the
read-only `mimeapps.list`.

## Layout of the code

| Path | What it is |
| --- | --- |
| `core/` | the engine and the model: the filesystem, tasks, undo, trash, clipboard, places, search, git, archives. No drawing. |
| `ui/` | the window: columns, the status line, the prompt line, the spot pane, tabs |
| `preview/` | the preview column, which uses the editor and viewer widgets and `hecate-preview` |
| `dnd/` | drag and drop and the file clipboard |
| `dbus/` | `org.freedesktop.FileManager1` and single-instance handling |
| `portal/` | the `--portal` file chooser |
| `pad/` | the gamepad layout and the pad's keys |

## Safety

- Consent prompts (overwrite, delete for good, admin operations) are armed for a moment and ignore
  held keys, so a held Enter cannot run them.
- Admin operations go through `hecate-satchel-helper`, which works on file descriptors and refuses
  paths that cross a symlink a user can swap.
- Archives are browsed through `libarchive` and `sevenz-rust2`. Extraction refuses zip-slip entries:
  nothing lands outside the target folder.
- A removable drive is treated as hostile: its owner fields prove nothing.

## Known limits

- The file manager is not yet the default. H1 is David's week-long trial on his PC, and XF is the
  review that comes before it.
- Satchel has a pad layout (`pad/`). Pad input forwarded from the shell is task J1; its hand-back
  says what is wired.
