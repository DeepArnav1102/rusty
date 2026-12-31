"""Run with /usr/bin/python3 under a test display, against an extracted .deb."""
import os
from pathlib import Path
import sys
import tempfile

import gi
gi.require_version("Gtk", "3.0")
from gi.repository import GLib, Gtk

sys.path.insert(0, "target/extracted/usr/lib/rusty-setup")
import setup


def click():
    dialog = next(w for w in Gtk.Window.list_toplevels() if isinstance(w, Gtk.Dialog))
    button = dialog.get_widget_for_response(1)
    steps.append((button.get_label(), button.get_sensitive()))
    if not button.get_sensitive():
        for widget in dialog.get_content_area().get_children():
            if isinstance(widget, Gtk.CheckButton):
                widget.set_active(True)
    button.clicked()
    return True


with tempfile.TemporaryDirectory() as home:
    os.environ.update(HOME=home, PATH="/usr/bin")
    steps = []
    GLib.timeout_add(100, click)
    setup.main()
    assert steps == [("Next", True), ("Next", False), ("Install", True), ("Finish", True)], steps
    setup.verify(Path(home) / ".local/bin")
