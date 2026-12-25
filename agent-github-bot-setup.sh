#!/usr/bin/env bash
set -euo pipefail

BLOOD_VERSION=0.0.23
BLOOD_SHA256=22bc7b4896607dfc0d69dab91db54416b94367b81646e77d12054f682866ec9a
CLANG_VERSION=19
WGPU_VERSION=29.0.1.1
WGPU_SHA256=95a4d90c071005a98d03eab348beaa6b07e16eb00d1dcdb9f8348f75eb97ec5a
WINDOW_PACKAGES=(
  fontconfig fonts-liberation imagemagick mesa-vulkan-drivers unzip xdotool xvfb
  libfontconfig-dev libfreetype-dev libharfbuzz-dev libvulkan1 libwayland-dev
  libxcb-randr0-dev libxcb-render0-dev libxcb1-dev libxkbcommon-dev
)

BLOOD_HOME="$HOME/.blood"
TOOLCHAIN="$BLOOD_HOME/toolchains/v$BLOOD_VERSION"
CC="/usr/bin/clang-$CLANG_VERSION"

if [ "$(uname -sm)" != "Linux x86_64" ]; then
  echo "This script supports Linux x86_64 only. See blood/README.md for macOS." >&2
  exit 1
fi

missing=()
for package in "clang-$CLANG_VERSION" curl git "${WINDOW_PACKAGES[@]}"; do
  dpkg-query -W -f='${Status}' "$package" 2>/dev/null | grep -q 'install ok installed' || missing+=("$package")
done
if [ "${#missing[@]}" -gt 0 ]; then
  sudo apt-get update -qq
  sudo DEBIAN_FRONTEND=noninteractive apt-get install -yqq --no-install-recommends "${missing[@]}"
fi

if [ ! -x "$TOOLCHAIN/blood" ] || [ ! -s "$TOOLCHAIN/std-store/sysroot.k2" ]; then
  if [ -e "$TOOLCHAIN" ]; then
    echo "$TOOLCHAIN is incomplete. Remove it and run this script again." >&2
    exit 1
  fi
  mkdir -p "$BLOOD_HOME/toolchains"
  work=$(mktemp -d "$BLOOD_HOME/toolchains/.install.XXXXXX")
  trap 'chmod -R u+w "$work"; rm -rf "$work"' EXIT
  archive="blood-$BLOOD_VERSION-linux-x86_64.tar.gz"
  curl -fsSL --retry 3 "https://github.com/anomalyco/blood/releases/download/v$BLOOD_VERSION/$archive" -o "$work/$archive"
  echo "$BLOOD_SHA256  $work/$archive" | sha256sum -c --quiet -
  mkdir "$work/blood"
  tar -xzf "$work/$archive" -C "$work/blood"
  mv "$work/blood" "$TOOLCHAIN"
fi

if [ ! -e /usr/local/lib/libwgpu_native.so ] || [ ! -e /usr/local/include/webgpu/webgpu.h ]; then
  wgpu=$(mktemp -d)
  curl -fsSL --retry 3 "https://github.com/gfx-rs/wgpu-native/releases/download/v$WGPU_VERSION/wgpu-linux-x86_64-release.zip" -o "$wgpu/wgpu.zip"
  echo "$WGPU_SHA256  $wgpu/wgpu.zip" | sha256sum -c --quiet -
  unzip -q "$wgpu/wgpu.zip" -d "$wgpu/files"
  sudo install -D -m 644 -t /usr/local/include/webgpu "$wgpu"/files/include/webgpu/*.h
  sudo install -m 755 "$wgpu/files/lib/libwgpu_native.so" /usr/local/lib/libwgpu_native.so
  sudo ldconfig
  rm -rf "$wgpu"
fi

mkdir -p "$BLOOD_HOME/bin"
ln -sfn "$TOOLCHAIN" "$BLOOD_HOME/default"
ln -sfn ../default/blood "$BLOOD_HOME/bin/blood"

if [ -n "${GITHUB_PATH:-}" ] && [ -n "${GITHUB_ENV:-}" ]; then
  echo "$BLOOD_HOME/bin" >> "$GITHUB_PATH"
  echo "BLOOD_CC=$CC" >> "$GITHUB_ENV"
fi

"$BLOOD_HOME/bin/blood" --version
(cd "$(dirname "${BASH_SOURCE[0]}")/blood" && "$BLOOD_HOME/bin/blood" pkg fetch)
echo "Run: export PATH=\"$BLOOD_HOME/bin:\$PATH\" BLOOD_CC=\"$CC\""
