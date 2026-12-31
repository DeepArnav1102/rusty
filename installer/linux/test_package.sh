#!/bin/bash
# Run only inside the disposable CI container.
set -euo pipefail
test -f /.dockerenv
source /etc/os-release
echo "Testing on $PRETTY_NAME"
case "$ID" in
  arch)
    pacman -Syu --noconfirm --needed xorg-server-xvfb desktop-file-utils shadow util-linux
    pacman -U --noconfirm /packages/*.pkg.tar.zst
    pacman -Qk rusty-setup
    remove=(pacman -R --noconfirm rusty-setup)
    ;;
  fedora)
    dnf -y install xorg-x11-server-Xvfb desktop-file-utils shadow-utils util-linux /packages/*.rpm
    rpm -V rusty-setup
    remove=(rpm -e rusty-setup)
    ;;
  ubuntu)
    export DEBIAN_FRONTEND=noninteractive
    apt-get update
    apt-get install -y xvfb desktop-file-utils /packages/*.deb
    dpkg -V rusty-setup
    remove=(dpkg -r rusty-setup)
    ;;
  *) exit 1 ;;
esac
desktop=/usr/share/applications/rusty-setup.desktop
desktop-file-validate "$desktop"
grep -Fx 'Exec=/usr/bin/python3 /usr/lib/rusty-setup/setup.py' "$desktop"
useradd -m tester
Xvfb :99 -screen 0 1366x768x24 -nolisten tcp &
trap 'kill "$!" || true' EXIT
timeout 90 runuser -u tester -- env DISPLAY=:99 PYTHONDONTWRITEBYTECODE=1 \
  /usr/bin/python3 /tests/test_installed.py
"${remove[@]}"
test ! -e "$desktop"
test ! -e /usr/lib/rusty-setup/setup.py
