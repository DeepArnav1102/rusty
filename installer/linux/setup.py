#!/usr/bin/python3
import os
import shutil
import subprocess
import tempfile
from pathlib import Path

SOURCE = Path(__file__).resolve().parent
TOOLS = ("rusty", "rty", "kg")
PROFILE = '\n# Rusty Setup\nexport PATH="$PATH:$HOME/.local/bin"\n'
FILES = (*TOOLS, "LICENSE", "LICENSE-MIT")


def remove_build(build):
    if build.is_symlink() or not build.is_dir():
        return
    for name in FILES:
        (build / name).unlink(missing_ok=True)
    if not any(build.iterdir()):
        build.rmdir()


def verify(folder):
    for name, *args in (("rusty", "--version"), ("rty", "--version"),
                        ("kg", "--help"), ("rusty", "graph", "--help")):
        subprocess.run([folder / name, *args], check=True, capture_output=True, timeout=15)


def change(home, remove=False):
    root = home / ".local/share/rusty-setup"
    bin_dir = home / ".local/bin"
    active = root / "current"
    profile = home / ".profile"
    if root.is_symlink() or (root.exists() and not (root / ".owned").is_file()):
        raise ValueError(f"Unrecognized installation: {root}")
    if remove and not root.exists():
        return
    previous = os.readlink(active) if active.is_symlink() else None
    if previous and (not previous.startswith("build-") or "/" in previous):
        raise ValueError("Unexpected installation link")
    links = {bin_dir / name: active / name for name in TOOLS}
    owned = [link for link, target in links.items()
             if link.is_symlink() and os.readlink(link) == str(target)]
    if remove:
        for link in owned:
            link.unlink()
        if (root / ".profile-added").exists() and profile.exists():
            text = profile.read_text()
            if PROFILE in text:
                profile.write_text(text.replace(PROFILE, "", 1))
        if previous:
            active.unlink()
            remove_build(root / previous)
        (root / ".profile-added").unlink(missing_ok=True)
        (root / ".owned").unlink()
        if not any(root.iterdir()):
            root.rmdir()
        return
    for link in links:
        if os.path.lexists(link) and link not in owned:
            raise ValueError(f"Already in use: {link}")
        other = shutil.which(link.name)
        if other and Path(other) != link:
            raise ValueError(f"Another installation was found: {other}")
    bin_dir.mkdir(parents=True, exist_ok=True)
    root.mkdir(parents=True, exist_ok=True)
    (root / ".owned").touch()
    build = Path(tempfile.mkdtemp(prefix="build-", dir=root))
    pending = root / "pending"
    created = []
    try:
        for name in FILES:
            shutil.copy2(SOURCE / name, build / name)
        verify(build)
        pending.unlink(missing_ok=True)
        pending.symlink_to(build.name)
        for link, target in links.items():
            if link not in owned:
                link.symlink_to(target)
                created.append(link)
        pending.replace(active)
        verify(bin_dir)
        if str(bin_dir) not in os.get_exec_path() and (
                not profile.exists() or PROFILE not in profile.read_text()):
            (root / ".profile-added").touch()
            with profile.open("a") as out:
                out.write(PROFILE)
    except Exception:
        if active.is_symlink() and os.readlink(active) == build.name:
            if previous:
                pending.symlink_to(previous)
                pending.replace(active)
            else:
                active.unlink()
        for link in created:
            link.unlink()
        shutil.rmtree(build)
        raise
    if previous:
        remove_build(root / previous)


def main():
    import gi
    gi.require_version("Gtk", "3.0")
    from gi.repository import Gtk
    home = Path.home()
    installed = (home / ".local/share/rusty-setup/.owned").exists()
    dialog = Gtk.Dialog(title="Rusty Setup")
    dialog.set_default_size(540, 380)
    dialog.add_button("Cancel", Gtk.ResponseType.CANCEL)
    if installed:
        dialog.add_button("Remove Rusty", 2)
    next_button = dialog.add_button("Next", 1)
    box = dialog.get_content_area()
    box.set_border_width(20)
    box.set_spacing(14)
    label = Gtk.Label(label="Welcome to Rusty Setup\n\n" + (SOURCE / "version").read_text()
                      + "\nInstall rusty, rty and kg for this account."
                      + ("\nChoose Next to upgrade or repair." if installed else ""))
    label.set_line_wrap(True)
    box.add(label)
    dialog.show_all()
    action = dialog.run()
    if action not in (1, 2):
        return
    remove = action == 2
    if installed:
        dialog.get_widget_for_response(2).hide()
    if remove:
        label.set_text("Remove Rusty from this account?\nYour projects will be kept.")
        next_button.set_label("Remove")
    else:
        label.set_text("License agreement")
        scroll = Gtk.ScrolledWindow()
        view = Gtk.TextView(editable=False, wrap_mode=Gtk.WrapMode.WORD)
        view.get_buffer().set_text((SOURCE / "LICENSE").read_text())
        scroll.add(view)
        box.pack_start(scroll, True, True, 0)
        agree = Gtk.CheckButton(label="I accept the agreement and have written permission to use Rusty.")
        box.add(agree)
        next_button.set_sensitive(False)
        agree.connect("toggled", lambda check: next_button.set_sensitive(check.get_active()))
        box.show_all()
        if dialog.run() != 1 or not agree.get_active():
            return
        scroll.hide()
        agree.hide()
        label.set_text("Ready to install\n\nFiles: ~/.local/share/rusty-setup\n"
                       "Commands: ~/.local/bin\n\nSetup adds this directory to PATH "
                       "in ~/.profile if needed.")
        next_button.set_label("Install")
    if dialog.run() != 1:
        return
    dialog.set_sensitive(False)
    label.set_text("Removing Rusty…" if remove else "Installing and verifying Rusty…")
    dialog.get_window().get_display().flush()
    try:
        change(home, remove)
        label.set_text("Rusty removed. Remove Rusty Setup in Software if desired." if remove
                       else "Rusty installed successfully. Sign out and back in to refresh PATH.")
    except Exception as exc:
        label.set_text(f"Setup failed:\n{exc}")
    dialog.set_sensitive(True)
    dialog.get_widget_for_response(Gtk.ResponseType.CANCEL).hide()
    next_button.set_label("Finish")
    dialog.run()


if __name__ == "__main__":
    main()
