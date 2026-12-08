# Wave 13: e2e perf (TestInputLatencyBudget, EDITOR_E2E_PERF=1)

## Root cause of "no-frame-after-input"
Not a product defect. The qa harness reads frames from the app output (MYGO_FRAME_STATS=all). MyGo 1.0 changed the line:
0.10 "frame N took X ms: build B (painted again), layout L, paint P, present R" ->
1.0 "frame N took X ms: animation A, layout L (m measured, ...), paint P (n painted, ...), present R (...)".
`qa.ParseFrames` matched only the old text, so it parsed zero frames; `Burst` counted frames by the marker alone,
so it saw frames, but `len(b.Frames) == 0` raised the flag in every scenario.

## Fix (harness only, e2e/qa/latency.go, e2e/qa/latency_test.go, e2e/qa_latency_test.go)
- Regex follows the 1.0 line; `Frame.Build` became `Frame.Animation`.
- Removed the repaint concept (`frameRepaintMarker`, `Frame.Repaint`, `Built`, `CountBuiltFrames`): 1.0 logs no "painted again" lines; every drawn frame is a frame.
  `Burst` uses `CountFrames` / `ParseFrames`.
- `TestParseFrames` uses real 1.0 lines (and the "N frames a second" line that must not count); `TestBuiltFramesSkipRepaints` is gone with the concept.
- internal/telemetry and internal/workspace are unchanged: MyGo 1.0 has no per-frame build hook (ui.OnFrame is a frame loop), so
  `FrameStarted` runs from the root `ObserveInput` (view.go) and frame time is measured for input-driven frames only. Input latency
  (Input -> Painted) is real. Frames from async results are not recorded as frame metrics (was recorded by BuildStarted at 0.10).

## Disk read of "open the 100k-file folder"
Not migration-caused. It is the startup read of the process (rusage bytes read), and it depends on the page cache: the first run after
a rebuild reads 1 MiB (cold binary), the next runs read under 64 KiB (no flag in 3 of 4 reruns). 176 KiB in perf1 was the cold case.

## Left open (needs a quiet machine or other owners)
- "toggle sidebar": 1 idle frame about 1.0 s after the button click (a frame with the look of a caret-blink frame, then silence).
  The scenario allows 0 idle frames. After a plain pointer move the blink goes on (frames every 0.5 s), after the click one frame at +1.0 s
  and then none. Not found whether MyGo or app code asks it; no app timer of 1 s exists (grep of After/Tooltip delay 400 ms).
- Memory budgets: startup 156-158 MiB (budget 156), "switch tab" 168-173 (163), "text search over all files" 216-228 (194),
  "expand a 2000-entry folder" 174 (162), "open the 1 GB file" 175 (161) once. Not seen in perf1 (that run had no frame data but did check memory),
  so they may come from other agents' changes made since (search/finder) or load; recheck on a quiet machine.
- switch tab latency p95 108-156 ms (budget 120 / first frame 65) under load.
- Source Control/GitHub scenarios and restore-200-buffers: other agents.
