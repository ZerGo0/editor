# Wave 14: perf, workspace area

Measured with `EDITOR_E2E_PERF=1`, `TestInputLatencyBudget`. Baseline is 51df2d3 (MyGo 0.10). The machine had a load average of 3-5 from other agents, so CPU numbers vary by up to 30 percent between runs.

## Root causes and fixes

- Toggle sidebar idle frame. The session snapshot (`tabState`) read `CursorPos` and `Selections` of mounted editors. In MyGo 1.0 these accessors call `ensure`, then `update`, then `root.Relayout()`, so every session save (1 s debounce) drew a frame. Fix: `internal/workspace/cursorcache.go` watches cursor and selections once per mounted editor (`trackCursor`, called from `editorContent`) and the snapshot reads the cache (`cursorOf`). `ScrollY` and `Folded` do not relayout and stay direct.
- Startup and most memory flags. `resources/resources.go` read the four font files into a temp copy before registering them. The fonts are now `//go:embed` byte slices registered directly, so no second copy stays in the heap.
- Switch tab CPU. A cold tab switch flipped about 22 native menu items false then true (`viewstate.go` reported `Editor=false` until the editor mounted). Each flip costs about 7 ms in the darwin menu retab. `editorComing` now predicts that an editor will mount, so the items do not churn.
- List empty state. `el.Children(o.Empty)` mounts the empty state even when rows exist. `internal/design/list/view.go` now wraps it in `ui.Show` with an `emptiness` reader.
- Expand a 20k folder. Per-node signal reads (`filter`, `edit.Get`, `ignored`, `clip`, `git`) ran 20k times inside memo and watch scopes, and each tracked read costs. Fixes in `internal/workspace/filetree`: reads hoisted out of the node loops (`decorate`, `visibleRows`, `nodes`, `hidden`); `decorate` works in place; `relOf` is a fast path for repo-relative paths; `statusOf` and `matchPositions` replace per-node closures; `node` lost `access` and `label`; the snapshot keeps `order` as `[]*node` and sizes its maps from the last build (`shownHint`). `ui.Tree` calls the children function for every item, so `kidsOf` returns nil for a file before it reads `shown` (20k tracked reads removed).

## Numbers (CPU per run, ms; budget in brackets)

| Scenario | Baseline | After migration | Now |
| --- | --- | --- | --- |
| expand a 20k-entry folder | 15 (22 under same load) | 30 | 13 to 28 (load dependent), p95 first frame 5 to 17 ms |
| toggle sidebar idle frames | 0 | 1 | 0 |
| switch tab with 200 tabs | see perf-base | over | 41 (budget 55) |
| switch focus between 8 groups p95 | 56 to 84 | 58 | 6 to 9 |
| expand a 2000-entry folder | memory 162 MiB | 174 MiB | 150 MiB peak |
| startup memory | | over | within budget |

## Left

- Leak check "no frame after input": the scenario closes 51 times for 50 tabs. The last close has nothing to close, so no frame draws. Same in the baseline. It needs a harness change (not in scope).
- Switch tab: most of the remaining CPU is child git processes for each newly opened tab (`git show <oid>:path`, `git show :path`, `git blame --porcelain`) from `internal/gitui` (`blamestatus.go`, `gutter.go`).
- Native menu item updates stay expensive (about 7 ms for 22 items); avoid flipping many items per tab switch.
- Expand 20k: `ui.Tree` copies each `node` by value into its entry list; a smaller `node` lowers the cost further.

## Patterns

- Do not call `editor.State` accessors (`CursorPos`, `Selections`, `Version`) from periodic or session code on a mounted editor; they relayout.
- Do not read font files into memory to register them; embed bytes.
- Hoist signal reads out of per-item loops inside memo, watch and children scopes.
- `ui.Tree` calls its children function for every item, so make the leaf case free.
