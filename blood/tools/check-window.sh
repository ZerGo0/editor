#!/usr/bin/env bash
set -euo pipefail

if [ $# -ne 2 ]; then
  echo "usage: $0 <editor binary> <output folder>" >&2
  exit 64
fi

if [ "$(uname)" = Linux ] && [ -z "${DISPLAY:-}" ]; then
  exec xvfb-run -a -s "-screen 0 1280x840x24" "$0" "$@"
fi

START_SECONDS=60
OPEN_SECONDS=10
BLANK_PNG_BYTES=10000

binary=$(cd "$(dirname "$1")" && pwd)/$(basename "$1")
mkdir -p "$2"
output=$(cd "$2" && pwd)
work=$(mktemp -d)
data="$work/data"
log="$data/logs/editor.log"
pid=""

finish() {
  if [ -n "$pid" ] && kill -0 "$pid" 2>/dev/null; then
    kill "$pid"
    wait "$pid" 2>/dev/null || true
  fi
  cp "$data"/logs/*.log "$output" 2>/dev/null || true
  rm -rf "$work"
}
trap finish EXIT

fail() {
  echo "$1" >&2
  cat "$data"/logs/*.log "$output/output.txt" >&2 2>/dev/null || true
  exit 1
}

mkdir -p "$work/project/pkg"
printf 'package main\n\nimport "fmt"\n\nfunc main() {\n\tfmt.Println("hello")\n}\n' > "$work/project/main.go"
printf '# Test project\n' > "$work/project/README.md"
printf 'package pkg\n' > "$work/project/pkg/pkg.go"

EDITOR_BLOOD_DATA="$data" EDITOR_BLOOD_SCREENSHOT="$output/window.png" "$binary" "$work/project" > "$output/output.txt" 2>&1 &
pid=$!

for _ in $(seq "$((START_SECONDS * 10))"); do
  if grep -q "first frame" "$log" 2>/dev/null; then break; fi
  kill -0 "$pid" 2>/dev/null || fail "The app closed before the first frame."
  sleep 0.1
done
grep "first frame" "$log" || fail "The app drew no frame in $START_SECONDS seconds."

sleep "$OPEN_SECONDS"
kill -0 "$pid" 2>/dev/null || fail "The app did not stay open for $OPEN_SECONDS seconds."
if [ "$(uname)" = Darwin ]; then
  screencapture -x "$output/screen.png" || echo "The screen capture failed." >&2
else
  import -window root "$output/window.png"
fi

[ -s "$output/window.png" ] || fail "The app saved no screenshot."
size=$(wc -c < "$output/window.png")
[ "$size" -ge "$BLANK_PNG_BYTES" ] || fail "The screenshot is blank: $size bytes."
echo "The window stayed open for $OPEN_SECONDS seconds. Screenshot: $output/window.png ($size bytes)."
