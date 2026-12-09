# Wave 16: search in the 1 GB file, parallel scan

## Before and after (EDITOR_E2E_PERF=1, scenario "search in the 1 GB file", 2 samples, 3 runs per measure)
- Before (serial, 1 MiB windows): CPU 241-260 ms per run, latency p95 532 ms, disk read 325369 KiB per run (cold page cache; the whole file is read once over the 3 runs).
- After (all cores, 256 KiB chunks), warm page cache, 11 runs: CPU 328-526 ms, latency p95 65-81 ms, no disk flag, no memory flag.
- After, cold page cache (the fixture evicted, seen in about 3 of 14 runs while another agent ran tests): p95 532 ms (the first sample reads 1 GB from disk at about 1.9 GB/s), disk read 325369 KiB per run, CPU 328-373 ms. Not fixable in app code; a linear search over a cold 1 GB file reads 1 GB.
- Standalone measure (1 GB file, needle at the end, warm): serial 400 ms wall and CPU; 2 cores 207 ms; 4 cores 107 ms; 8 cores 74 ms (CPU 570 ms); 10 cores 70 ms (CPU 620 ms).
- CPU rises with the core count: 85 percent of it is the kernel copy in pread (page cache to buffer), which does not scale on the efficiency cores. Fold (lowerASCII) and bytes.Index are about 10 percent.

## Design (internal/largefile)
- find.go: `Find` maps (from, backward) to a range of match start offsets with `snapshot.starts` and calls `snapshot.scan`. Result is the same as before: forward = first match with start >= from, backward = last match with start < min(from, size-m+1).
- findscan.go: the range is cut into chunks of `findChunk` (256 KiB) start offsets, counted from the search origin (the same cut as the old serial loop). A chunk reads its window with `m-1` extra bytes (needle overlap), folds it when the search ignores case, and runs bytes.Index (forward) or bytes.LastIndex (backward).
- `runtime.GOMAXPROCS` workers (fewer when there are fewer chunks; one worker runs on the calling goroutine, so a small file starts no goroutine) take chunk numbers in search order from an atomic counter. Each worker has one buffer, reused for all its chunks.
- First match in search order: a worker that finds a match, or an error, in chunk k lowers `limit` to k when k is below the current event. Workers stop taking chunks at or above `limit`; chunks below k are all taken already and run to the end, so a match in chunk k is final once all workers return. A match in an earlier chunk replaces a later one.
- Cancel: each chunk checks the context first (`window`), so Escape, a new Enter and the Match Case toggle stop the scan after at most one chunk per worker. findbar.go is unchanged: the search goroutine, seq/cancel rules and wrap-around call `Find` as before.
- findChunk 1 MiB -> 256 KiB: same wall time (70-80 ms), 4 times less buffer memory (2.5 MiB instead of 10 MiB), about 10 percent less CPU, and it is the direct-read threshold of the source (`directReadMin`), so every chunk still bypasses the block cache.

## Tests (largefile)
- findscan_test.go: needle at chunk edges for a start that is not chunk aligned, first match in search order wins (forward and backward), misses and out-of-range starts, case folding across a chunk edge, random comparison against a plain strings scan (forward and backward, 40 cases), cancel in the middle of a scan (countdown context; both directions, stops early).
- findbar_test.go: wrap-around over several chunks, forward and backward.
- find_test.go: the position list of TestFindAcrossBoundaries was reordered (`findChunk-4` now comes before `5*blockSize-1`) because it assumes sorted positions and findChunk is now 4 blocks.
- go test -race passes for the package.

## Budget "search in the 1 GB file" (e2e/qa_budgets_test.go)
- latency 50 ms -> 105 ms: worst warm p95 81 ms x 1.25 = 101 ms, rounded up.
- cpu 20 ms -> 660 ms: worst warm run 526 ms x 1.25 = 658 ms, rounded up.
- Unchanged: firstFrame 30 ms (measured at most 11 ms), peak 157 MiB (no memory flag in the last 11 runs; the 1 MiB chunk version measured 161-167 MiB), read 64 KiB (warm cache: no disk flag), write, idle, data, startup fields.
- The old values (20 ms, 64 KiB, 50 ms) came from a baseline in which the search never ran (wave14-perf-editor.md).
- Known flake: with a cold page cache the scenario reports disk read 325369 KiB and p95 532 ms against 64 KiB and 105 ms. Warm budgets were chosen because the fixture is just written (cached) in a normal run and the budget should catch a regression of the warm scan. If cold runs must pass, use read about 400 MiB and latency about 700 ms.

## Other scenarios
- search in the 200k-line file: passes in 3 of 3 runs (p95 7-8 ms).
- search in the 50 MB single-line file: latency p95 29-46 ms (passes 50 ms), CPU 49-55 ms per run against the unchanged 20 ms budget (flag). With a serial scan (one worker) the same scenario measured CPU 25-36 ms and p95 46-62 ms, so the CPU flag was already there on this machine and a serial scan cannot meet 20 ms for a 50 MB pread either. The parallel scan trades about 20 ms more CPU for 15 ms less latency there. Budget not touched (task scope).
