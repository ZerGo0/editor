# Wave 16: perf, word wrap toggle restarts the caret blink

## Change
internal/workspace/wordwrap.go `ToggleWordWrap`: after `applyWrapping` and `Refresh`, the active editor calls `SetSelections(Selections()...)`. The diff and virtual-tab path (`configChanged`) is unchanged: no scenario toggles wrap there, and a diff has no caret blink.
Test: internal/workspace/wordwrap_test.go `TestAltZKeepsTheSelection` (the selection is the same after Alt+Z).

## Why this call
The editor restarts the blink at the next frame when `ed.blinkAgain` is set (ui/editor mount.go:239). `blinkAgain` is set by `setSels` (editor.go:639) and by edits (edit.go:82) only. There is no public blink call in beta.8, and no public selection setter with `revealNone` (those are internal: commands, input, multicursor). `State.SetSelections` is the one public way.

Side effects of `SetSelections(Selections()...)`:
- It reveals the caret (`revealFit`, the minimal scroll). A caret off screen scrolls into view on Alt+Z. The user accepts this. With wrap on the caret row can move, so this is also not wrong.
- `newSel` makes new selection ids, so `slices.Equal` is false even for the same range: one extra identical entry in the Undo Selection list, the redo list is dropped, a suggestion is dropped, the sticky column goal is reset to -1. All are invisible for a single caret; a multi-selection keeps its ranges (tested by Selections()).
- The blink restarts only for a focused editor (`startBlink` returns when not focused), which is the case for Alt+Z.

## Numbers
turn on word wrap in the 200k-line file (p95 budget 50 ms; the scenario has 2 samples per run):
- Before (3 runs): median 156.6 / 186.6 / 191.9 ms, p95 192.5 / 194.3 / 192.0 ms, 3 to 7 frames.
- After, when another agent loaded the machine (3 runs): p95 75.4 / 72.8 / 25.3 ms, 5 to 6 frames in the two slow runs (the 4 ms measure steps spread over more frames under load).
- After, 5 more runs (quiet machine): p95 12.7 / 25.2 / 23.6 / 12.6 / 12.6 ms, median 9.2 to 13.8 ms, 2 frames. Budget met.
- The slow runs were under CPU load from other work. Rerun it alone before trusting a failure.

scroll to the end of the 200k-line file with word wrap (3 runs): p95 2.2 / 0.8 / 2.4 ms, pass.

turn on word wrap in the 100k-line file with 160 characters per line: unchanged by this change and still over budget. 3 quiet-ish runs: median 556 ms (35 frames, p95 562 ms); under load 1.0 s and 1.5 s (82 to 100 frames). The cost is in ui/editor (4 ms wrap steps, one frame each). A pure MyGo repro: 33 frames, about 136 ms of work. The upstream issue text is in .mygo-migration/notes/mygo-issue-wrap.md (not filed).

## Checks
- go vet -gcflags=-e ./internal/workspace/, gofmt, go test ./internal/workspace/ (whole package) pass; `go tool mygo vet .` prints nothing.
- e2e: TestAltZWrapsTheStackedDiff, TestInternational (Alt+Z) pass.
