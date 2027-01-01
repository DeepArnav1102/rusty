"""Exercise the packaged GTK wizard under a disposable home and display."""
import os
from pathlib import Path
import subprocess
import sys
import tempfile
from unittest.mock import patch

import gi
gi.require_version("Gtk", "3.0")
from gi.repository import GLib, Gtk

sys.path.insert(0, os.environ.get("SETUP_DIR", "/usr/lib/rusty-setup"))
import setup


def wizard(*actions):
    todo = list(actions)
    errors = []

    def click():
        dialog = next(w for w in Gtk.Window.list_toplevels() if isinstance(w, Gtk.Dialog))
        try:
            action = todo.pop(0)
            button = dialog.get_widget_for_response(1)
            if action in ("Accept", "Decline"):
                assert not button.get_sensitive()
                check = next(w for w in dialog.get_content_area().get_children()
                             if isinstance(w, Gtk.CheckButton))
                assert not check.get_active()
                if action == "Accept":
                    check.set_active(True)
                    assert button.get_sensitive()
                    action = "Next"
                else:
                    action = "Cancel"
            if action == "Cancel":
                button = dialog.get_widget_for_response(Gtk.ResponseType.CANCEL)
            if action == "Remove Rusty":
                button = dialog.get_widget_for_response(2)
            assert button.get_label() == action, (action, button.get_label())
            assert button.get_sensitive() and button.get_visible()
            if action == "Finish":
                text = next(w.get_text() for w in dialog.get_content_area().get_children()
                            if isinstance(w, Gtk.Label))
                assert not text.startswith("Setup failed"), text
            button.clicked()
        except Exception as exc:
            errors.append(exc)
            dialog.response(Gtk.ResponseType.CANCEL)
            return False
        return bool(todo)

    GLib.timeout_add(50, click)
    setup.main()
    for window in Gtk.Window.list_toplevels():
        window.destroy()
    if errors:
        raise errors[0]
    assert not todo, todo
    print("PASS", *actions, flush=True)


with tempfile.TemporaryDirectory(prefix="Rusty test ü ") as tmp:
    home = Path(tmp)
    os.environ.update(HOME=tmp, PATH="/usr/bin")
    profile = home / ".profile"
    profile.write_text("# keep\n")
    tools = home / ".local/bin"
    wizard("Cancel")
    wizard("Next", "Decline")
    wizard("Next", "Accept", "Cancel")
    assert not tools.exists() and profile.read_text() == "# keep\n"
    wizard("Next", "Accept", "Install", "Finish")
    setup.verify(tools)
    repo = home / "example project"
    repo.mkdir()
    (repo / "demo.py").write_text("def hello(): return 42\n")
    subprocess.run(["/bin/sh", "-ec", """
        . "$HOME/.profile"
        rusty --version
        rty --version
        kg --version
        rusty init
        rusty add demo.py
        rusty commit --author 'Tester <test@example.org>' -m 'Smoke test'
        rty status
        rusty graph --help >/dev/null
        kg --help >/dev/null
    """], cwd=repo, check=True)
    previous = (tools / "rusty").resolve()
    with patch.object(setup, "verify", side_effect=[None, RuntimeError("test rollback")]):
        try:
            setup.change(home)
        except RuntimeError as error:
            assert str(error) == "test rollback"
        else:
            raise AssertionError("Expected rollback")
    assert (tools / "rusty").resolve() == previous
    setup.verify(tools)
    (tools / "rty").unlink()
    wizard("Next", "Accept", "Install", "Finish")
    setup.verify(tools)
    assert profile.read_text().count(setup.PROFILE) == 1
    wizard("Remove Rusty", "Cancel")
    setup.verify(tools)
    wizard("Remove Rusty", "Remove", "Finish")
    assert all(not os.path.lexists(tools / name) for name in setup.TOOLS)
    assert profile.read_text() == "# keep\n"
    assert (repo / ".rusty").is_dir() and (repo / "demo.py").exists()
    (tools / "kg").write_text("unrelated")
    try:
        setup.change(home)
    except ValueError:
        assert (tools / "kg").read_text() == "unrelated"
    else:
        raise AssertionError("Existing executable overwritten")
    print("PASS repository, rollback, repair, removal, conflict protection")
