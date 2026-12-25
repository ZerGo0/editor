#!/usr/bin/env bash
set -euo pipefail

BLOOD_VERSION=0.0.23
BLOOD_SHA256=22bc7b4896607dfc0d69dab91db54416b94367b81646e77d12054f682866ec9a
CLANG_VERSION=19

BLOOD_HOME="$HOME/.blood"
TOOLCHAIN="$BLOOD_HOME/toolchains/v$BLOOD_VERSION"
CC="/usr/bin/clang-$CLANG_VERSION"

if [ "$(uname -sm)" != "Linux x86_64" ]; then
  echo "This script supports Linux x86_64 only. See blood/README.md for macOS." >&2
  exit 1
fi

missing=()
for package in "clang-$CLANG_VERSION" curl git; do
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
