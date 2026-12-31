#!/bin/bash
set -euo pipefail
cd target/setup
version=$1
mkdir -p root/usr/local/lib/rusty-vcs scripts remove resources
cp payload/* root/usr/local/lib/rusty-vcs/
cp payload/LICENSE resources/License.txt
cp ../../installer/macos/preinstall scripts/
cp ../../installer/macos/postinstall scripts/
cp ../../installer/macos/uninstall remove/postinstall
chmod +x scripts/* remove/*
pkgbuild --root root/usr/local/lib/rusty-vcs --install-location /usr/local/lib/rusty-vcs \
  --scripts scripts --identifier org.rustyvcs.cli --version "$version" cli.pkg
# macOS Bash 3.2 treats empty arrays as unset under nounset. "$@" is safe.
set --
if [[ -n ${INSTALLER_IDENTITY:-} ]]; then
  set -- --sign "$INSTALLER_IDENTITY"
fi
productbuild --synthesize --package cli.pkg distribution.xml
sed -i '' '/<installer-gui-script/a\
  <title>Rusty</title><license file="License.txt"/><domains enable_localSystem="true" enable_currentUserHome="false" enable_anywhere="false"/>
' distribution.xml
productbuild --distribution distribution.xml --resources resources "$@" "out/Rusty-$version-$(uname -m).pkg"
pkgbuild --nopayload --scripts remove --identifier org.rustyvcs.remove --version "$version" \
  "$@" "out/Uninstall-Rusty-$version-$(uname -m).pkg"
