# Wave 5: internal/insights

Package done: internal/insights. `go vet -gcflags=-e` clean, `go test` passes (5 tests, 2 new: TestListKeys, TestListFollowsGroups), gofmt clean, `go tool mygo vet` clean, no `TODO(mygo 1.0)`.

## Exported API changes (old -> new)
- `insights.List` zero value -> `insights.NewList() *List` (makes the signals, the open set and the selection). Caller internal/workspace/insights.go: `todoList, problemList insights.List` -> `*insights.List`, set in initInsights with `insights.NewList()` BEFORE `addPanel` (it takes `.Focus` as a method value).
- `List.Filter`: `string` -> `*ui.Signal[string]`. `field.SearchInput(problemsFilter, w.insights.problemList.Filter, ...)` takes it as it is.
- `(*List).View(c, label, empty, key uint64, groups func() []Group, rel, open)` -> `View(label, empty string, groups func() []Group, rel, open)`. Call it ONCE in the view. `key` is gone: `groups` runs in a memo, so it must READ SIGNALS (e.g. the TODO index generation, problemsGen, tabs, config errors as signals); the list rebuilds when they change. Equal results (same paths and entries) do not rebuild rows, so the caller's configErrors signature/key bump in problemsView is no longer needed.
- `Focus() bool`, `CollapseAll()`, `EntryMenu`, `Entry`, `Group`: unchanged. `Focus` returns false when the tree is not mounted (no rows or the panel is not shown).

## Patterns
- Tree over a grouped model: a memo builds `outline{roots, kids map}`; tree items (T) carry everything a row shows (key, count, Entry), so a row remakes when its data changes.
- Auto-expand new groups once: `ui.WatchFunc(rows.Get, apply)` adds unseen roots to the Expanded set (made before the tree mounts, so the first frame is open).
- Keys of the chosen row (Space, Cmd+C): `tree.OnKey` reads the selection signal with Peek and returns false when no row is chosen, so the tree keeps its own keys.
- Empty vs list: `ui.Show(empty, emptyState, tree)`; the empty state switches with `ui.DynamicOn` on "filtered".

## Behavior not kept
- None found. Enter and double click use `OnActivate` (0.10 `Submitted`).

## Open
- TestDesignRules (internal/design) not run: other internal/design packages (chrome, picker, ...) do not compile yet.
