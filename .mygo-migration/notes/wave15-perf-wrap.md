# Wave 15: perf, word wrap (stopped early, no code changed)

State: no product file was changed. go build ./... and go vet -gcflags=-e on internal/workspace, internal/document, internal/multidiff pass.

## Numbers (from e2e2.txt and perf-base.txt)
- turn on word wrap in the 200k-line file: baseline 30.4 ms median, 31.8 ms p95. After migration 132.5 ms median, 194.3 ms p95 (4 frames). Budget p95 50 ms.
- turn on word wrap in the 100k-line file with 160 characters per line: baseline 34 ms median. After migration 560 ms median, 652 ms p95 (38 frames, 5 ms build). Budget p95 50 ms.
- Scroll-with-wrap scenarios are fine (under 1 ms).
- Not re-measured in this wave.

## Read so far (ui/editor, beta.6)
- mount.go:240 Place calls `v.measureWraps(ed.anchorLine, 4*time.Millisecond)` each frame. mount.go:354 requests `ed.nextFrame()` while measureWraps reports more work. So the wrap of a file with long lines is measured in 4 ms steps, one frame per step (about 36 frames for the 100k x 160 file).
- view.go:1528 measureWraps measures first the lines within 200 lines or 64 KiB of `near`, then continues from `v.wrapAt` over the whole file. The visible lines are therefore right in the first frame; the rest is background work that the quiet window of the scenario counts.
- mount.go:197 ContentSize (FitContent editors, not diffs) measures with a 1 s budget in one call. A FitContent editor is not used for a plain tab.
- state.go:413 SetScrollX ignores x while `st.SoftWrap != st.ed.toggledWrap`; the field order matters only for horizontal scroll.
- The app side (internal/workspace/wordwrap.go ToggleWordWrap) already sets SoftWrap/WrapColumn on the active editor and calls Refresh, with no remount (wave 14).

## Open ideas, not tried
1. The 200k case: the 200 ms p95 is a caret blink frame inside the quiet window (wave 14). Try restarting the blink on the toggle (the way typing does) so the blink frame falls at a fixed time, or confirm with MYGO_FRAME_STATS=all that the blink frame is the only extra frame. Check how the editor restarts the blink (ed.blinkAgain, mount.go Place) and whether State has a public call for it.
2. The 100k x 160 case: the scenario latency is the time to quiet, which is dominated by 36 frames of 4 ms steps at about 15 ms cadence. The app cannot raise the 4 ms budget (constant in mount.go:240). If a public API measures synchronously for the viewport only and leaves the rest lazy, use it; none was found in state.go (search `measureWraps` callers: diffmount.go:238, diffview.go:733, mount.go:197, mount.go:240 only).
3. If neither works, the cost is inside MyGo. Proposed upstream issue text:

   Title: ui/editor: wrap measurement of the whole text runs as one frame per 4 ms after a SoftWrap change
   What: after `State.SoftWrap = true; State.Refresh()` on a 100k-line text with 160 chars per line (16 MB), the editor needs 36 to 38 frames (about 560 ms) until it is quiet. Each frame measures wraps of the lines far from the view, though no row of them shows.
   Where: ui/editor/mount.go:240 (`v.measureWraps(ed.anchorLine, 4*time.Millisecond)`) and :354 (`ed.nextFrame()` while `more`); view.go:1528 measureWraps walks every line from `v.wrapAt`.
   Repro: toggle SoftWrap on a plain editor.State holding the file, wait until no frame is drawn for 300 ms.
   Numbers: 34 ms (pre-migration 0.10), 560 ms median (beta.6), 38 frames, 5 ms build per frame.
   Ask: estimate rows for lines far from the view (LineTop already documents estimates) and measure them only when they come near the view, or measure with a larger budget when the window has no input pending.

## Next step
Run both scenarios with MYGO_FRAME_STATS=all, one at a time, and classify every frame (blink, measure step, real change). Then try idea 1; if the 200k p95 stays above 50 ms, report it as harness-counted blink. For the 100k case write the issue above with fresh numbers.
