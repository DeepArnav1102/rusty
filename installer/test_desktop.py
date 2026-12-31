"""Destructive package lifecycle tests: disposable GitHub-hosted runners only."""
import hashlib
import os
from pathlib import Path
import platform
import subprocess
import sys
import tempfile
import time
import traceback


def run(*args, **kwargs):
    result = subprocess.run(args, capture_output=True, text=True, timeout=100, **kwargs)
    if result.returncode:
        raise RuntimeError(f"{args}: {result.stdout} {result.stderr}")
    return result.stdout.strip()


def package(pattern):
    [path] = Path("packages").resolve().glob(pattern)
    checksum = Path(str(path) + ".sha256").read_text().split()[0]
    assert hashlib.sha256(path.read_bytes()).hexdigest() == checksum
    print("Verified", path.name)
    return path


def smoke(directory, repo, version):
    for name in ("rusty", "rty", "kg"):
        cmd = directory / (name + (".exe" if os.name == "nt" else ""))
        assert cmd.is_file()
        output = run(cmd, "--version")
        print(output)
        if name != "kg":
            assert output.endswith(version), output
        run(cmd, "--help")
    run(directory / "rusty", "graph", "--help")
    repo.mkdir()
    (repo / "demo.py").write_text("def hello(): return 42\n")
    for args in (["rusty", "init"], ["rusty", "add", "demo.py"],
                 ["rusty", "commit", "--author", "Tester <test@example.org>", "-m", "Smoke test"],
                 ["rty", "status"], ["kg", "--help"]):
        run(*args, cwd=repo)
    assert (repo / ".rusty").is_dir()
    print("PASS commands and commit through PATH")


def mac(repo):
    arch = platform.machine()
    pkg = package(f"Rusty-*-{arch}.pkg")
    uninstall = package(f"Uninstall-Rusty-*-{arch}.pkg")
    version = pkg.name.split("-")[1]
    assert uninstall.name == "Uninstall-" + pkg.name
    expanded = repo.parent / "expanded"
    run("pkgutil", "--expand", pkg, expanded)
    assert "License.txt" in (expanded / "Distribution").read_text()
    assert (expanded / "Resources/License.txt").stat().st_size > 0
    directory = Path("/usr/local/lib/rusty-vcs")
    links = Path("/usr/local/bin")
    assert not os.path.lexists(directory)
    for name in ("rusty", "rty", "kg"):
        assert not os.path.lexists(links / name), name
    run("sudo", "mkdir", "-p", links)
    conflict = links / "kg"
    run("sudo", "touch", conflict)
    cmd = ["sudo", "/usr/sbin/installer", "-pkg", pkg, "-target", "/"]
    assert subprocess.run(cmd, timeout=90).returncode != 0
    assert conflict.is_file() and not directory.exists()
    run("sudo", "rm", conflict)
    print("PASS license resource and existing command protection")
    run(*cmd)
    for name in ("rusty", "rty", "kg"):
        assert (links / name).resolve() == directory / name
        run("lipo", directory / name, "-verify_arch", arch)
    smoke(links, repo, version)
    run("sudo", "rm", links / "rty")
    run(*cmd)
    assert run("rty", "--version").endswith(version)
    print("PASS repair")
    run("sudo", "/usr/sbin/installer", "-pkg", uninstall, "-target", "/")
    assert not directory.exists()
    for name in ("rusty", "rty", "kg"):
        assert not os.path.lexists(links / name)


def windows(repo):
    import ctypes as c
    from ctypes import wintypes as w
    import winreg

    gui = c.windll.user32
    callback = c.WINFUNCTYPE(w.BOOL, w.HWND, w.LPARAM)
    pkg = package("Rusty-Setup-*-x64.exe")
    version = pkg.name.split("-")[2]
    app = Path(os.environ["LOCALAPPDATA"]) / "Programs/Rusty"
    directory = app / "bin"
    assert not app.exists()

    def path():
        with winreg.OpenKey(winreg.HKEY_CURRENT_USER, "Environment") as key:
            try:
                return winreg.QueryValueEx(key, "Path")[0]
            except FileNotFoundError:
                return ""

    def controls():
        result = {}
        text = c.create_unicode_buffer(2048)

        @callback
        def child(hwnd, _):
            handle = w.HWND(hwnd)
            if gui.IsWindowVisible(handle):
                text.value = ""
                gui.SendMessageW(handle, 13, len(text), c.byref(text))
                label = text.value.replace("&", "").strip()
                if label:
                    result[label[:140]] = handle
            return True

        @callback
        def top(hwnd, _):
            handle = w.HWND(hwnd)
            gui.GetWindowTextW(handle, text, len(text))
            if gui.IsWindowVisible(handle) and ("Rusty" in text.value or text.value in (
                    "Exit Setup", "Setup", "Folder Exists", "Confirm Folder Replace")):
                gui.EnumChildWindows(handle, child, 0)
            return True

        gui.EnumWindows(top, 0)
        return result

    def wizard(mode):
        log = repo.parent / f"{mode}.log"
        proc = subprocess.Popen([pkg, f"/LOG={log}", "/NORESTART", "/SP-"])
        accepted = False
        last = []
        deadline = time.monotonic() + 80
        while proc.poll() is None and time.monotonic() < deadline:
            time.sleep(0.4)
            buttons = controls()
            last = list(buttons)
            if mode == "conflict" and any("Existing binaries found" in x for x in last):
                print("PASS conflict warning")
                mode = "cancel"
            consent = next((h for s, h in buttons.items() if s.startswith("I accept the terms")), None)
            if consent and not accepted:
                nxt = next(h for s, h in buttons.items() if s.startswith("Next"))
                assert not gui.IsWindowEnabled(nxt)
                if mode != "cancel":
                    gui.PostMessageW(consent, 0xF5, 0, 0)
                    accepted = True
                    continue
            choices = ("Yes", "Cancel") if mode == "cancel" and (consent or accepted or "Yes" in buttons) else (
                "Yes", "Next", "Install", "Finish")
            for name in choices:
                button = next((h for s, h in buttons.items() if s.rstrip(" >") == name), None)
                if button and gui.IsWindowEnabled(button):
                    gui.PostMessageW(button, 0xF5, 0, 0)
                    break
        if proc.poll() is None:
            subprocess.run(["taskkill", "/PID", str(proc.pid), "/T", "/F"], check=False)
            proc.wait(timeout=10)
            tail = log.read_text(errors="replace")[-600:] if log.exists() else ""
            raise RuntimeError(f"Wizard stalled {mode}: {last} {tail}")
        assert (mode == "cancel" and proc.returncode != 0) or (
            mode in ("install", "repair") and accepted and proc.returncode == 0), (mode, proc.returncode, last)
        print("PASS wizard", mode)

    before = path()
    wizard("cancel")
    assert not app.exists() and path() == before
    directory.mkdir(parents=True)
    conflict = directory / "kg.exe"
    conflict.write_bytes(b"keep")
    wizard("conflict")
    assert conflict.read_bytes() == b"keep" and path() == before
    conflict.unlink()
    directory.rmdir()
    app.rmdir()
    wizard("install")
    assert path().split(";").count(str(directory)) == 1
    os.environ["PATH"] += ";" + os.path.expandvars(path())
    try:
        smoke(directory, repo, version)
    except RuntimeError as error:
        if not os.environ.get("CHECK_KNOWN_FAILURE") or "path is outside the repository: demo.py" not in str(error):
            raise
        print("::warning::Reproduced published Windows 1.0.0 add failure; continuing removal tests.")
    (directory / "rty.exe").unlink()
    wizard("repair")
    assert run("rty", "--version").endswith(version)
    assert path().split(";").count(str(directory)) == 1
    run(app / "unins000.exe", "/VERYSILENT", "/NORESTART", "/SUPPRESSMSGBOXES")
    # Inno can hand removal off to a temporary copy of the uninstaller.
    deadline = time.monotonic() + 30
    while time.monotonic() < deadline and (path() != before or app.exists()):
        time.sleep(0.25)
    assert path() == before, "User PATH was not restored"
    assert not directory.exists(), list(directory.iterdir())


if __name__ == "__main__":
    try:
        assert os.environ.get("GITHUB_ACTIONS") == "true" and os.environ.get("RUNNER_ENVIRONMENT") == "github-hosted"
        with tempfile.TemporaryDirectory(ignore_cleanup_errors=True) as tmp:
            repo = Path(tmp) / "Example project"
            (windows if os.name == "nt" else mac)(repo)
            assert (repo / ".rusty").is_dir() and (repo / "demo.py").exists()
            print("PASS uninstall and project preservation")
    except Exception:
        print("::error::" + traceback.format_exc().replace("\n", " | ")[-3200:])
        raise
