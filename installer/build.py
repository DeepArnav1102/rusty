"""Build a native installer from the checkout. Run with Python 3.11+."""
import hashlib
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tomllib

ROOT = Path(__file__).resolve().parents[1]
os.chdir(ROOT)
work = ROOT / "target/setup"
payload = work / "payload"
out = work / "out"
version = tomllib.loads(Path("Cargo.toml").read_text())["package"]["version"]
windows = sys.platform == "win32"
suffix = ".exe" if windows else ""


def run(*args):
    subprocess.run(args, check=True)


if "--stage-only" not in sys.argv:
    for manifest in ("Cargo.toml", "kg/Cargo.toml"):
        run("cargo", "build", "--release", "--locked", "--manifest-path", manifest,
            "--bins", "--target-dir", Path(manifest).parent / "target")
if work.exists():
    shutil.rmtree(work)
payload.mkdir(parents=True)
out.mkdir()
for notice in ("LICENSE", "kg/LICENSE-MIT"):
    shutil.copy2(notice, payload)
for name in ("rusty", "rty", "kg"):
    binary = name + suffix
    shutil.copy2(Path("kg" if name == "kg" else ".") / "target/release" / binary, payload)
    if sys.platform == "darwin" and os.getenv("APPLICATION_IDENTITY"):
        run("codesign", "--force", "--timestamp", "--options", "runtime", "--sign",
            os.environ["APPLICATION_IDENTITY"], payload / binary)
    run(payload / binary, "--help" if name == "kg" else "--version")
run(payload / ("rusty" + suffix), "graph", "--help")

if windows:
    compiler = shutil.which("iscc") or r"C:\Program Files (x86)\Inno Setup 6\ISCC.exe"
    flags = []
    if os.getenv("WINDOWS_SIGN"):
        signer = os.environ["WINDOWS_SIGN"]
        for exe in payload.glob("*.exe"):
            run(f'{signer} "{exe}"')
        flags = ["/DSigned", f"/Srustysign={signer} $f"]
    run(compiler, f"/DVersion={version}", *flags, "installer/windows/Rusty.iss")
elif sys.platform == "darwin":
    run("bash", "installer/macos/build.sh", version)
    if os.getenv("NOTARY_PROFILE"):
        for pkg in out.glob("*.pkg"):
            run("xcrun", "notarytool", "submit", pkg, "--wait", "--keychain-profile",
                os.environ["NOTARY_PROFILE"])
            run("xcrun", "stapler", "staple", pkg)
            run("spctl", "--assess", "--type", "install", pkg)
elif sys.platform == "linux" and os.uname().machine == "x86_64":
    run("bash", "installer/linux/build.sh", version)
    run("bash", "installer/linux/packages.sh", version)
    if os.getenv("GPG_KEY"):
        for package in list(out.iterdir()):
            run("gpg", "--local-user", os.environ["GPG_KEY"], "--armor", "--detach-sign", package)
else:
    sys.exit("Unsupported build platform")
for artifact in list(out.iterdir()):
    with artifact.open("rb") as stream:
        digest = hashlib.file_digest(stream, "sha256").hexdigest()
    (out / (artifact.name + ".sha256")).write_text(f"{digest}  {artifact.name}\n")
    print(artifact)
