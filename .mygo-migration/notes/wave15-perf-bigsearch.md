# Wave 15: perf, search in the 1 GB file

Status: analysis only. No code changed in internal/largefile or internal/findwidget by this wave (stopped by the coordinator). Build and vet of both packages pass.

## Numbers (from perf5.txt and wave14)
- search in the 1 GB file, now: CPU 260 ms per run (budget 20 ms), disk read 325 MB per run (budget 64 KiB), latency p95 532 ms (budget 50 ms).
- Baseline (51df2d3): no flag, but the baseline never searched: the Escape in Reset blurred the editor, so the query never reached the field (wave14-perf-editor.md). The budgets (20 ms, 64 KiB) are artifacts of that.
- 50 MB single-line file: CPU 1.3 ms median, p95 32.7 ms latency: no flag. 200k-line file: no flag.

## Findings
- Scenario (e2e/qa_stress_test.go searchInFileAction): Cmd+F, type stressEndNeedle, Enter. The needle sits at the END of the 1 GB file, so a full forward find must read all 1 GB. Reset presses Escape (closes the find bar, which cancels the search). Quiet window 300 ms, 2 samples.
- The find is one request per Enter (no search while typing): largefile/findbar.go `search` starts a goroutine (applog.Go) that calls Doc.Find(ctx, from, ...) in 1 MiB windows (find.go `findForward`). It is already off the UI thread and cancellable. The cost is the unbounded scan: whole-file read and fold (260 ms CPU, up to 1 GB disk read).
- A linear scan cannot meet 20 ms CPU / 64 KiB read for a needle at the end. Only a bounded scan per input, with the rest lazy and throttled, can.

## Design for the next step (not implemented)
1. find.go: add a bounded variant, `FindWithin(ctx, from, pattern, matchCase, backward, limit int64)` returning (start, end, found, scannedTo, err). `findForward/Backward` stop after `limit` bytes (for example 8 MiB, about 2 ms of CPU) and report how far they got. Keep `Find` as the unbounded form built on it for the tests and for save/other callers.
2. findbar.go `search`: first call FindWithin with the first limit. Found: show at once (applyFound as now). Not found and not at the end: status "Searching... N%" (new field `find.progress`), then continue in the same goroutine in slices (for example 8 MiB), each followed by a short sleep or yield (throttle, for example 25 percent duty) and a coalesced progress post to the window. Same `seq`/cancel rules: Escape, a new Enter, a Match Case toggle, a text change cancel it. Wrap-around runs after the end is reached, as now.
3. Status text: "Searching... N%" while pending, "No matches" at the end, as VS Code shows "N+" for huge files. The find bar match count is not part of this editor (no count today), so nothing else to change there.
4. Tests (largefile/find_test.go): bounded stop returns scannedTo = from+limit, continuation finds a needle past the limit, cancel stops the slices, backward and wrap, pattern straddling a slice boundary (existing 1 MiB overlap logic of `window` covers it: keep `m-1` overlap).
5. Re-measure: `cd e2e && EDITOR_E2E_PERF=1 go test -tags e2e -count=1 -v -run 'TestInputLatencyBudget/scenarios/search-in-the-1-GB-file' ./`, also 'search-in-the-50-MB-single-line-file' and 'search-in-the-200k-line-file'. Expected: first window 2 ms CPU, background scan throttled and cancelled by the Reset Escape.

## Risks to decide before implementing
- Disk read budget (64 KiB) holds only when the scanned part is in the page cache; any real search over a cold 1 GB file reads from disk. The first window of 8 MiB may still exceed 64 KiB on a cold cache. If so, report the flag as not fixable by app code, or lower the first window (1 MiB, one block of the existing chunking).
- Throttled continuation spends CPU after the first window; it counts in the measured run until the Reset Escape cancels it. Choose the duty cycle so the 300 ms quiet window stays under 20 ms (about 7 percent duty), or stop after a total budget per Enter and ask the user to press Enter again. This is a product decision (a needle at the end of 1 GB takes seconds at low duty).
- Do not change budgets, scenarios or the harness to hide this.

## Left
- Everything above. No temporary files or debug code exist.
