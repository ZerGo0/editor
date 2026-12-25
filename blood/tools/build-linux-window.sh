#!/usr/bin/env bash
set -euo pipefail
export PATH="$HOME/.blood/bin:$PATH"

if [ $# -ne 1 ]; then
  echo "usage: $0 <output binary>" >&2
  exit 64
fi

WGPU_VERSION=29.0.1.1
WGPU_SHA256=95a4d90c071005a98d03eab348beaa6b07e16eb00d1dcdb9f8348f75eb97ec5a
RUNTIME_PACKAGES=(mesa-vulkan-drivers libvulkan1 xvfb xdotool xclip imagemagick unzip fontconfig fonts-liberation
  libwayland-client0 libxkbcommon0 libxcb1 libxcb-randr0 libharfbuzz0b libfontconfig1 libfreetype6)
HEADER_PACKAGES=(libwayland-dev libxkbcommon-dev libxcb1-dev libxcb-randr0-dev libxcb-render0-dev
  libharfbuzz-dev libfontconfig-dev libfreetype-dev)
LINKED_LIBRARIES=(wayland-client xkbcommon xcb xcb-randr harfbuzz fontconfig freetype)

output=$(realpath -m "$1")
source_dir=$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)
cache="${XDG_CACHE_HOME:-$HOME/.cache}/blood-editor-linux"
prefix="$cache/prefix"
workspace="$cache/workspace"
packages="${XDG_CACHE_HOME:-$HOME/.cache}/blood/v1/pkgs"
system_libraries=/usr/lib/x86_64-linux-gnu

missing=()
for package in "${RUNTIME_PACKAGES[@]}"; do
  dpkg-query -W -f='${Status}' "$package" 2>/dev/null | grep -q 'install ok installed' || missing+=("$package")
done
if [ "${#missing[@]}" -gt 0 ]; then
  sudo apt-get update -qq
  sudo DEBIAN_FRONTEND=noninteractive apt-get install -yqq --no-install-recommends "${missing[@]}"
fi

if [ ! -e "$prefix/ready" ]; then
  rm -rf "$prefix"
  mkdir -p "$prefix/debs" "$prefix/wgpu" "$prefix/lib"
  (cd "$prefix/debs" && apt-get download -qq "${HEADER_PACKAGES[@]}")
  for deb in "$prefix"/debs/*.deb; do dpkg-deb -x "$deb" "$prefix/root"; done
  for name in "${LINKED_LIBRARIES[@]}"; do
    versions=("$system_libraries/lib$name.so".*)
    ln -s "${versions[0]}" "$prefix/lib/lib$name.so"
  done
  curl -fsSL --retry 3 -o "$prefix/wgpu.zip" \
    "https://github.com/gfx-rs/wgpu-native/releases/download/v$WGPU_VERSION/wgpu-linux-x86_64-release.zip"
  echo "$WGPU_SHA256  $prefix/wgpu.zip" | sha256sum -c --quiet -
  unzip -q "$prefix/wgpu.zip" -d "$prefix/wgpu"
  touch "$prefix/ready"
fi

compiler="$prefix/clang"
cat > "$compiler" <<EOF
#!/bin/sh
exec /usr/bin/clang-19 -DUI_LINUX_HAS_WGPU=1 -I"$prefix/wgpu/include" -I"$prefix/root/usr/include" \\
  -I"$prefix/root/usr/include/freetype2" -I"$prefix/root/usr/include/harfbuzz" \\
  -L"$prefix/wgpu/lib" -L"$prefix/lib" -Wl,-rpath,"$prefix/wgpu/lib" "\$@"
EOF
chmod +x "$compiler"

(cd "$source_dir" && blood pkg fetch >/dev/null)
mkdir -p "$workspace"
find "$workspace" -mindepth 1 -maxdepth 1 ! -name .blood -exec chmod -R u+w {} + -exec rm -rf {} +
mapfile -t members < <(sed -n 's/.*members: \[\(.*\)\].*/\1/p' "$source_dir/workspace.blood" | tr -d '" ' | tr ',' '\n')
for member in "${members[@]}"; do
  cp -r "$source_dir/$member" "$workspace/$member"
  sed -i -e 's/, source: \.Blood//' -e 's/, allow_callbacks: \[[^]]*\]//' "$workspace/$member/package.blood"
done
while read -r hash path; do
  mkdir -p "$workspace/$path"
  cp -r "$packages/$hash/." "$workspace/$path"
  chmod -R u+w "$workspace/$path"
  members+=("$path")
done < <(awk '/^ *hash:/ {gsub(/"|blake3:/, "", $2); hash = $2} /^ *path:/ {gsub(/"/, "", $2); print hash, $2}' "$source_dir/package.lock")
{
  echo "Workspace {"
  printf '    members: ['
  printf '"%s", ' "${members[@]}" | sed 's/, $//'
  echo "]"
  grep toolchain: "$source_dir/workspace.blood"
  echo "}"
} > "$workspace/workspace.blood"

mkdir -p "$(dirname "$output")"
(cd "$workspace" && BLOOD_CC="$compiler" blood build app --release -o "$output")
ln -sfn "$source_dir/resources" "$(dirname "$output")/resources"
echo "Built $output"
