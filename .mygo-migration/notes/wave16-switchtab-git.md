# Wave 16: switch tab, git child processes

## Cause
Each newly shown tab started 3 git processes: `git show :path` (diff base, gutter.go), `git show <HEAD>:path` and `git blame --porcelain <HEAD> -- path` (blamestatus.go). The blame cache held one path, so a revisit ran HEAD show and blame again.

## Fix
- The blame status keeps one entry per path (bounded by `maxBases`), keyed by HEAD OID and by whether the path is staged. `headChanged` clears it.
- When the path has no staged change, the index blob equals the HEAD blob, so the blame reuses the diff base buffer and skips `git show <HEAD>:path`. It waits for the base load (`baseRev`). A staged or conflicted path, or a missing base, still loads the HEAD blob.
- `statusFacts` records the staged paths; `evictOne` owns the bounded-map eviction for bases and blame entries.

## Numbers (EDITOR_E2E_PERF=1, scenario "switch tab", 11 runs, CPU per run incl. children, ms; budget 45)
- Before: 36.3 (1 run), commands per new tab: 3.
- After: 32.3, 32.1, 26.2; commands per new tab: 2 (`git show :path`, `git blame`). Revisit of a tab: 0.
- Child CPU over 11 runs: 226 before, 190, 189, 151 after.

## Left
- A persistent `git cat-file --batch` process would remove the last `git show` spawn, but it needs an index-change restart rule.
