# Wave 14: perf, editor and large files

Method: perf scenarios (EDITOR_E2E_PERF=1, one scenario at a time), temporary e2e tests (deleted) for frames, heap and CPU profiles. Baseline = 51df2d3 copy.

## search in the 200k-line file, 50 MB single-line file, 1 GB file: no-frame-after-input
Cause: in MyGo 1.0 an Escape that nothing takes blurs the focused element (docs/ui/input.md). The scenario Reset presses Escape, so the editor lost focus and Cmd+F reached nothing. In the app this also meant: Escape in an editor with nothing to cancel dropped the keyboard focus.
Fix:
- workspace/editorstate.go `keepEscapeFocus` (hooked in config.go `configure`, OnInput): Escape runs editor.Cancel and is always taken, so the focus stays.
- largefile/input.go: Escape is always taken (`escape()` returns nothing).
- largefile/findbar.go: the find field selects its text on open (as the editor's find widget does), so typing replaces the old query instead of appending to it.
Side effect: the large-file searches now really run (in 51df2d3 the query never reached the field, so no search ran). 1 GB search: about 270 ms CPU and 0.5 s latency per run (one full scan, no way to be faster than a linear scan); 50 MB single line: 25 ms CPU. These flags (cpu/latency/disk read/budget 20 ms, 50 ms) cannot be met by a linear scan and are new only because the baseline did not search. `lowerASCII` (find.go) now folds 8 bytes at a time (CPU 515 ms -> 270 ms per 1 GB search).

## open the 1 GB file: disk read and memory
Cause: `largefile.Open` started the line index at once, and it read the whole file (4 MB at a time, 977 MiB when the file is not in the page cache). Each index step also posted a full relayout (`c.Post(s.changed)`, no coalescing: 15 MB of Slice garbage in the profile vs 1.5 MB in the baseline).
Fix (largefile): the index is now on demand.
- index.go: `request(off)`, `pending()`; the worker parks until a request, reads only what was asked, in chunks of at most 1 MB (indexChunk 16 blocks).
- doc.go: `IndexTo(off)`, `IndexAll()`, `IndexPending()`.
- view.go: `layout` asks for the index up to the view top only when the top has no line number and is within 32 MiB of the indexed part (`indexReach`); progress events are coalesced (`indexDue`) and relayout only when the frame has no line number or a cut line; the "Indexing lines" status shows only while a request is pending.
- nav.go: `findNewline`/`lineStartOf` ask for the index when a line is longer than the 4 KB probe (up to 1 MB ahead, then all), so a very long line still gets its true end (the 50 MB single-line file indexes itself at open, 50 MB read).
- save.go: a rebased source is indexed again only when the tree was exact before.
- doc_test.go: `waitIndexed` calls `IndexAll` first.
Behavior change: in a huge file the gutter shows "?" for lines the index has not reached (far jumps such as Cmd+Down), and the scrollbar is by bytes until the whole file is indexed (only a very long line, or a save of an exact tree, indexes everything). Before, the whole file was indexed in the background at open.
Numbers (open 1 GB, solo): footprint 142 MiB after open (was 176 in the run, 155 in baseline), disk read 80-92 KiB (was 488 MB; baseline 73 MB), CPU 15 ms (was 212 ms).

## word wrap in the 200k-line and 100k-line (160 chars) files
- Plain editor.State: set field + Refresh() works without a remount; there is no remount for plain editors (only diffs remount, keyed on wrapKey). `ToggleWordWrap` now applies the wrap only to the active editor and refreshes it (`applyWrapping` + `Refresh`) instead of `configChanged()` (which reconfigured and refreshed every open editor, with frames of 4 layouts). Diffs and virtual tabs still use `configChanged`.
- Real frames after Alt+Z in the 200k-line file: 2-3 frames done in about 17-25 ms (baseline about 33 ms).
- The remaining p95 of 170-195 ms in the scenario is the caret blink frame: the new harness counts every drawn frame, the old one skipped "painted again" frames, and the blink (500 ms cadence, not restarted by Alt+Z) falls inside the 300 ms quiet window about every second time. The baseline emitted the same blink frames; they were not counted. This needs a harness change (a frame with 0 measured/arranged and no bindings is a blink or idle frame): not touched here.
- 100k-line file with 160 chars: beta.6 measures the wraps in budgeted steps, one 4.3 ms layout per frame (36 frames, about 570 ms until quiet). The baseline did the same in about 19 "painted again" frames (4.4 ms each), also hidden by the old harness. App code cannot make it faster; a faster wrap measure belongs to ui/editor.
- wordwrap.go:9 warning: `w.config.Get()` removed from `wrapping`; its tracking callers (`contentOf`, `afterChange` through the activity version, the compare Watch) read `w.config` themselves.

## Left open
- Memory budgets for the 50 MB single-line file (open, scroll, search) and "type/save in the 5k-line file" and "app startup": footprint follows the page cache state of the fixture (the same 50 MB open measured 135 MiB when cached and 179 MiB when read from disk) and the startup footprint of the 1.0 runtime (157-173 MiB at startup against budgets of 145-166). Not a defect of the largefile code (heap in use is about 22 MiB in both builds).
- "type a character in the 200k-line file": 162 KiB disk read in one run (not in others): not reproduced.
- "open the 1 GB file": read 80-92 KiB against 64 KiB (first 64 KiB block plus OS read-ahead).
- Wrap scenarios: see above (harness blink counting, ui/editor incremental wrap measure).
