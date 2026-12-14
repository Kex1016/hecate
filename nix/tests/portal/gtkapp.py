#!/usr/bin/env python3
"""A GTK 4 app, the other side of Satchel's clipboard, drag and drop and file chooser.

    gtkapp.py choose <folder>     FileDialog.open through the FileChooser portal (GDK_DEBUG=portals)
    gtkapp.py paste               reads the clipboard as files once its window has focus
    gtkapp.py copy <path>...      puts the files on the clipboard (as GTK does: text/uri-list and
                                  the GNOME list), and keeps them there until stdin closes
    gtkapp.py secret <text>       copies text marked x-kde-passwordManagerHint=secret, as password
                                  managers do, until stdin closes
    gtkapp.py drop                a window that takes dropped files and prints them
    gtkapp.py drag <path>         a window whose label drags that file out (copy)

Prints `EVENT ...` lines while it runs and `RESULT <json>` for what it got. Every window is
titled `t1-<mode>`, so the test finds it in `hecate msg windows`.
"""
import json
import os
import sys
import threading

import gi

gi.require_version("Gtk", "4.0")
gi.require_version("Gdk", "4.0")
from gi.repository import Gdk, Gio, GLib, GObject, Gtk  # noqa: E402

mode, *args = sys.argv[1:]


def say(kind, **kw):
    print(kind + " " + json.dumps(kw), flush=True)


def quit_on_stdin_eof(app):
    def wait():
        sys.stdin.read()
        GLib.idle_add(app.quit)

    threading.Thread(target=wait, daemon=True).start()


def label(text):
    lab = Gtk.Label(label=text)
    lab.set_hexpand(True)
    lab.set_vexpand(True)
    return lab


def files_of(value):
    """Paths in a Gdk.FileList (or a single Gio.File)."""
    if isinstance(value, Gdk.FileList):
        return [f.get_path() or f.get_uri() for f in value.get_files()]
    if isinstance(value, Gio.File):
        return [value.get_path() or value.get_uri()]
    return [str(value)]


def activate(app):
    win = Gtk.ApplicationWindow(application=app, title=f"t1-{mode}")
    win.set_default_size(800, 600)

    if mode == "choose":
        win.set_child(label("asks the FileChooser portal"))
        win.present()

        def ask():
            d = Gtk.FileDialog(modal=True, title="Pick a spell")
            d.set_initial_folder(Gio.File.new_for_path(args[0]))

            def done(dlg, res):
                try:
                    f = dlg.open_finish(res)
                    say("RESULT", response=0, uris=[f.get_uri()] if f else [])
                except GLib.Error as e:
                    say("RESULT", response=1, error=e.message)
                app.quit()

            d.open(win, None, done)
            return False

        GLib.timeout_add(1000, ask)

    elif mode == "paste":
        win.set_child(label("reads the clipboard"))
        win.present()
        read = {"done": False}

        def try_read(*_):
            if read["done"] or not win.is_active():
                return
            read["done"] = True
            clip = win.get_display().get_clipboard()
            say("EVENT", formats=clip.get_formats().to_string())

            def got(c, res):
                try:
                    value = c.read_value_finish(res)
                    say("RESULT", files=files_of(value))
                except GLib.Error as e:
                    say("RESULT", files=[], error=e.message)
                app.quit()

            clip.read_value_async(Gdk.FileList, GLib.PRIORITY_DEFAULT, None, got)

        win.connect("notify::is-active", try_read)
        GLib.timeout_add(500, lambda: (try_read(), not read["done"])[1])

    elif mode == "copy":
        win.set_child(label("holds files on the clipboard"))
        win.present()
        copied = {"done": False}

        def copy(*_):
            if copied["done"] or not win.is_active():
                return True
            copied["done"] = True
            files = Gdk.FileList.new_from_list([Gio.File.new_for_path(p) for p in args])
            v = GObjectValue(Gdk.FileList, files)
            win.get_display().get_clipboard().set_content(Gdk.ContentProvider.new_for_value(v))
            say("EVENT", copied=args)
            return False

        GLib.timeout_add(300, copy)
        quit_on_stdin_eof(app)

    elif mode == "secret":
        win.set_child(label("holds a secret on the clipboard"))
        win.present()
        copied = {"done": False}

        def copy(*_):
            if copied["done"] or not win.is_active():
                return True
            copied["done"] = True
            text = args[0].encode()
            provider = Gdk.ContentProvider.new_union([
                Gdk.ContentProvider.new_for_bytes("text/plain;charset=utf-8", GLib.Bytes.new(text)),
                Gdk.ContentProvider.new_for_bytes("text/plain", GLib.Bytes.new(text)),
                Gdk.ContentProvider.new_for_bytes("x-kde-passwordManagerHint", GLib.Bytes.new(b"secret")),
            ])
            win.get_display().get_clipboard().set_content(provider)
            say("EVENT", copied="secret")
            return False

        GLib.timeout_add(300, copy)
        quit_on_stdin_eof(app)

    elif mode == "drop":
        lab = label("drop files here")
        target = Gtk.DropTarget.new(Gdk.FileList, Gdk.DragAction.COPY)

        def dropped(t, value, x, y):
            say("RESULT", dropped=files_of(value))
            return True

        target.connect("drop", dropped)
        lab.add_controller(target)
        win.set_child(lab)
        win.present()
        quit_on_stdin_eof(app)

    elif mode == "drag":
        lab = label("drag me: " + os.path.basename(args[0]))
        source = Gtk.DragSource()
        source.set_actions(Gdk.DragAction.COPY)

        def prepare(s, x, y):
            files = Gdk.FileList.new_from_list([Gio.File.new_for_path(args[0])])
            say("EVENT", drag="prepare")
            return Gdk.ContentProvider.new_for_value(GObjectValue(Gdk.FileList, files))

        source.connect("prepare", prepare)
        source.connect("drag-end", lambda s, d, delete: say("EVENT", drag="end", delete=delete))
        lab.add_controller(source)
        win.set_child(lab)
        win.present()
        quit_on_stdin_eof(app)

    else:
        raise SystemExit(f"gtkapp.py: unknown mode {mode}")


def GObjectValue(gtype, value):
    v = GObject.Value()
    v.init(gtype.__gtype__)
    v.set_boxed(value)
    return v


app = Gtk.Application(application_id=f"org.example.T1.{mode.capitalize()}", flags=Gio.ApplicationFlags.NON_UNIQUE)
app.connect("activate", activate)
app.run([])
