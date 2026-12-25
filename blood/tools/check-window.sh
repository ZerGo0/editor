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
BACKUP_SECONDS=10
BLANK_PNG_BYTES=10000

binary=$(cd "$(dirname "$1")" && pwd)/$(basename "$1")
mkdir -p "$2"
output=$(cd "$2" && pwd)
work=$(mktemp -d)
data="$work/data"
log="$data/logs/editor.log"
pid=""

if [ "$(uname)" = Linux ]; then
  export HOME="$work/home" XDG_DATA_HOME="$work/home/data" XDG_CACHE_HOME="$work/home/cache"
  mkdir -p "$HOME"
fi

stop() {
  if [ -n "$pid" ] && kill -0 "$pid" 2>/dev/null; then
    kill "$@" "$pid"
    wait "$pid" 2>/dev/null || true
  fi
  pid=""
}

finish() {
  stop
  cp "$data"/logs/*.log "$output" 2>/dev/null || true
  rm -rf "$work"
}
trap finish EXIT

fail() {
  echo "error: $1" >&2
  cat "$data"/logs/*.log "$output/output.txt" >&2 2>/dev/null || true
  exit 1
}

expect_log() {
  for _ in $(seq "$(($2 * 10))"); do
    if grep -q "$1" "$log" 2>/dev/null; then
      grep "$1" "$log" | tail -1
      return
    fi
    kill -0 "$pid" 2>/dev/null || fail "The app closed before it wrote \"$1\"."
    sleep 0.1
  done
  fail "The app did not write \"$1\" in $2 seconds."
}

start() {
  EDITOR_BLOOD_DATA="$data" EDITOR_BLOOD_SCREENSHOT="$output/window.png" "$binary" "$work/project" >> "$output/output.txt" 2>&1 &
  pid=$!
  expect_log "first frame" "$START_SECONDS"
}

expect_picture() {
  [ -s "$1" ] || fail "The app saved no screenshot."
  local size
  size=$(wc -c < "$1")
  [ "$size" -ge "$BLANK_PNG_BYTES" ] || fail "The screenshot is blank: $size bytes."
  echo "Screenshot: $1 ($size bytes)."
}

mkdir -p "$work/project/pkg"
printf 'package main\n\nimport "fmt"\n\nfunc main() {\n\tfmt.Println("hello")\n}\n' > "$work/project/main.go"
printf '# Test project\n' > "$work/project/README.md"
printf 'package pkg\n' > "$work/project/pkg/pkg.go"
rm -f "$output"/{window,screen}.png "$output"/{editor,crash,before-crash}.log
: > "$output/output.txt"

if [ "$(uname)" = Darwin ]; then
  export EDITOR_BLOOD_PROBE=1
  start
  expect_log "menu bar: .*File.*Edit.*View" "$OPEN_SECONDS"
  expect_log "context menu: open" "$OPEN_SECONDS"
  expect_log "menu command: workbench.action.toggleSidebarVisibility" "$OPEN_SECONDS"
  sleep "$OPEN_SECONDS"
  kill -0 "$pid" 2>/dev/null || fail "The app did not stay open for $OPEN_SECONDS seconds."
  screencapture -x "$output/screen.png" || echo "The screen capture failed." >&2
else
  start
  file_row=(70 148)
  editor_page=(900 400)
  xdotool mousemove "${file_row[@]}" click --repeat 2 --delay 60 1 sleep 0.5 type "unsaved "
  for _ in $(seq "$((BACKUP_SECONDS * 10))"); do
    if grep -rqs "unsaved package main" "$data/Backups"; then break; fi
    sleep 0.1
  done
  grep -rqs "unsaved package main" "$data/Backups" || fail "The app did not store the unsaved text."
  [ "$(head -1 "$work/project/main.go")" = "package main" ] || fail "The app changed the file without a save."
  stop -9
  mv "$log" "$output/before-crash.log"
  start
  expect_log "restored unsaved changes in 1 files" "$OPEN_SECONDS"
  xdotool mousemove "${editor_page[@]}" click 3
  sleep "$OPEN_SECONDS"
  kill -0 "$pid" 2>/dev/null || fail "The app did not stay open for $OPEN_SECONDS seconds."
  import -window root "$output/window.png"
fi

expect_picture "$output/window.png"
echo "The window stayed open for $OPEN_SECONDS seconds."
