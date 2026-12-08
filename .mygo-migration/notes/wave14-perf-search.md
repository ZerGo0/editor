# Wave 14: perf, search

## Search Everywhere (All), big folder: frames-never-settle, p95 2.0 s (budget 370 ms)
Causes (all new under MyGo 1.0; the 0.10 harness did not count repaint frames, and the old text search was cancelled by the next sample):
1. `ui.ProgressBar` (indeterminate) in the query field animated for the whole text scan of 100k files (about 0.8 s idle, over 2 s under load): one frame per vsync.
   Fix: `Dialog.barBusy` (finder/view.go). In the All tab the bar follows only the quick results (`loading`) and replace; the text group is a secondary section, so its scan no longer animates the bar. The Text tab keeps the bar while it searches.
2. `picker.Results` passed the empty state to `l.Children(o.Empty)`. MyGo mounts those children even when the list has rows, so the skeleton (150 ms `After`) was mounted behind the rows and drew one extra frame 150 ms after the results.
   Fix: `l.Children(func() { ui.Show(rows empty, o.Empty) })` (design/picker/results.go). `list.View` (design/list/view.go) has the same `el.Children(o.Empty)` pattern: owner of design/list should apply the same wrap.
Result: median 31 ms, p95 32 ms, 2 frames (baseline 167 ms, 4 frames; after migration 1.6 s, 86-114 frames).

## Memory: Go to File (both), text search over all files
Peak footprint grows with the garbage the app allocates between two GCs (the app live heap is about 25 MiB, so the GC goal slack is large). Reduced allocation volume:
- textsearch: `Options.Rels` (paths relative to Root, no 100k absolute path strings, no `filepath.Rel` per file); workers take files from an atomic index (no producer goroutine/channel); one reusable read buffer per worker (dropped above 256 KiB); binary sniff before the full read; Linux/macOS reader on `syscall` (`content_unix.go`: no `os.File`, no `FileInfo`), other systems fall back to `os` (`content_other.go`). The text is a no-copy string over the buffer (SAFETY comment in `loadText`); every `Match` clones what it keeps. Allocation for 100k files: 123 MiB -> 48 MiB.
- finder/textrun.go: `fileSource` hands the index paths over as `Rels` when the scope is the project root; the pending batch slice is recycled.
- finder/view.go + dialog.go: while a search streams and the visible match rows are full (500 in Text, 5 in All), the stream no longer recomposes rows (it recomposed every 16 ms: 40 MB of row churn for 20000 matches); the final compose at the end of the search shows the final hint. 35 MiB -> 20 MiB allocated for the text search.
- finder/quick.go: the active document text is copied only for `@` and `:` queries; `relTo` has an allocation-free fast path.
- fuzzy (outside scope, smallest fix): `matchText` allocated a positions slice for every candidate (100k paths per keystroke); it now uses a scratch slice and clones on a match; `Filter` no longer reserves n results; ASCII strings skip `norm.NFC.IsNormalString` (8 B per call). Go to File over the big folder: 13 MiB -> 1 MiB garbage per query.

## Numbers (peak footprint / budget, MiB; start in brackets)
- text search over all files: baseline 207.2, after migration 225.2, now 195-203 in 3 of 6 runs under load; 195.2 / 198.3 / passes in quiet runs (budget 194).
- Go to File over the big folder: baseline 187.9, after migration 195.4, now 181-182 (budget 181; start moves 176-178 between runs).
- Go to File: baseline 162.8, after migration 161.9, now 160.7-163.9 (budget 159; start 156-157.6).

## Left open
- Go to File (small project) and, by about 1 MiB, Go to File over the big folder still touch the budget in some runs. The search side allocates 53 KiB per type/clear cycle in a Tester; the rest of the growth is window/harness (a11y snapshots, blink frames) and the GC phase. Needs a quiet machine; a lower app GC goal (outside search) would lower all of these.
- Text search of 100k files costs about 0.8 s idle (kernel `open` time, flat from 4 to 12 workers); only an index would make it faster.
- `design/list` `Empty` children mount behind rows (see above).
