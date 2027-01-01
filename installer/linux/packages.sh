#!/usr/bin/env bash
set -euo pipefail
cd target/setup
export RUSTY_VERSION="$1"
test "$(cat data/usr/lib/rusty-setup/version)" = "$RUSTY_VERSION"
mkdir -p out
if ! command -v nfpm >/dev/null; then
  curl --fail --silent --show-error --location --retry 3 \
    https://github.com/goreleaser/nfpm/releases/download/v2.49.2/nfpm_2.49.2_Linux_x86_64.tar.gz -o nfpm.tar.gz
  echo '494554fc9105c0bcea5c5e8e6cb9b4ac155ff5b22f27501c9e9e8d8803ca1c15  nfpm.tar.gz' | sha256sum -c -
  tar -xzf nfpm.tar.gz nfpm
  export PATH="$PWD:$PATH"
fi
config=../../installer/linux/nfpm.yaml
nfpm package -f "$config" -p archlinux -t "out/rusty-setup-$1-1-x86_64.pkg.tar.zst"
nfpm package -f "$config" -p rpm -t "out/rusty-setup-$1-1.x86_64.rpm"
