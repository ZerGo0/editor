#!/usr/bin/env bash
set -uo pipefail

if [ $# -lt 2 ]; then
  echo "usage: $0 <step name> <command> [argument...]" >&2
  exit 64
fi

MAX_LINES=40
LINES_AFTER_ERROR=5
MAX_LINE_CHARS=500

name="$1"
shift
summary="${GITHUB_STEP_SUMMARY:-/dev/stdout}"
output=$(mktemp)
trap 'rm -f "$output"' EXIT

"$@" 2>&1 | tee "$output"
status=$?

if [ "$status" -eq 0 ]; then
  printf -- '- %s: passed\n' "$name" >> "$summary"
  exit 0
fi

errors=$(awk -v max="$MAX_LINES" -v after="$LINES_AFTER_ERROR" -v chars="$MAX_LINE_CHARS" '
  /^refused / || /^ *fail / || /(^|[ :])error(\[|:)/ { left = after + 1 }
  left > 0 && shown < max { print substr($0, 1, chars); left--; shown++ }
' "$output")
[ -n "$errors" ] || errors=$(tail -n "$MAX_LINES" "$output")
printf -- '- %s: failed with exit code %s\n\n~~~~text\n%s\n~~~~\n\n' "$name" "$status" "$errors" >> "$summary"
exit "$status"
