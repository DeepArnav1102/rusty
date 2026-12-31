#!/usr/bin/env bash
set -euo pipefail
cd target/setup
mkdir -p data/usr/lib/rusty-setup data/usr/share/applications control
cp payload/* ../../installer/linux/setup.py data/usr/lib/rusty-setup/
echo "$1" > data/usr/lib/rusty-setup/version
cat > data/usr/share/applications/rusty-setup.desktop <<'EOF'
[Desktop Entry]
Type=Application
Name=Rusty Setup
Exec=/usr/bin/python3 /usr/lib/rusty-setup/setup.py
Icon=system-software-install
Terminal=false
Categories=Development;
EOF
cat > control/control <<EOF
Package: rusty-setup
Version: $1
Architecture: amd64
Maintainer: Rusty <DeepArnav1102@users.noreply.github.com>
Depends: python3 (>= 3.10), python3-gi, gir1.2-gtk-3.0, libc6 (>= 2.39), libgcc-s1
Description: Open Rusty Setup from Applications to install or remove Rusty
EOF
echo 2.0 > debian-binary
for part in control data; do
  tar --owner=0 --group=0 -C "$part" -czf "$part.tar.gz" .
done
ar rcs "out/Rusty-Setup-$1-amd64.deb" debian-binary control.tar.gz data.tar.gz
