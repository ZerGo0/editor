# Wave 4: internal/design/list

Package done: internal/design/list. `go vet -gcflags=-e` clean, `go test` passes (18 tests), gofmt clean, `go tool mygo vet` clean, no `TODO(mygo 1.0)`.

## Model
`list.View` wraps `ui.List`, `list.Tree` wraps `ui.Tree`. Both are keyed and virtualized (fixed `RowHeight` = token.RowHeight).
The row function `item(T) Item` runs ONCE when a row mounts (MyGo remakes a row only when its item T changes under its key,
compared with == or DeepEqual). So put everything the row shows into T (or a memo producing []T): label, open state, muted,
count... A plain field read in `item` never updates the row. Selection, list focus, hover, width fitting, row actions and
the twistie rotation are bindings inside the row: they update without a remount.

## Exported API changes (old -> new)
- `View(c, *ui.ListState, n, ViewOptions, func(i int) Item) ui.Element` ->
  `View[T, K, V Items[T]](items V, key func(T) K, o ViewOptions[T, K], item func(T) Item) *ui.ListElement[T, K]`.
  `Items[T]` = `[]T | func() []T | *ui.Signal[[]T] | *ui.Memo[[]T]`.
- `Tree[K](c, *ui.OutlineState[K], roots []K, children func(K) []K, ViewOptions, func(K) Item) ui.Element` ->
  `Tree[T, K, V Items[T]](roots V, key func(T) K, children func(T) []T, o ViewOptions[T, K], item func(T) Item) *ui.TreeElement[T, K]`.
  For a tree of paths (old K=string): `T = string`, `key = func(p string) string { return p }`.
  `children` returns nil for a leaf, a non-nil (maybe empty) slice for a branch (it gets the twistie).
- `ViewOptions` -> `ViewOptions[T any, K comparable]` (write the type args: `list.ViewOptions[fileRow, string]{...}`):
  `Label`, `Empty func()`, `Tree`, `Guides`, `Height` as before; `RowLabel func(i int) string` -> `func(T) string`
  (default AccessName(item(t))); new `Select *ui.Signal[K]`, `SelectMany *ui.Set[K]` (the old ListState.Selected/Selection),
  `Expanded *ui.Set[K]` (Tree only: the open keys; the old OutlineState.Open; nil = an internal set).
  Give the selection in the options, NOT by chaining `.Select`: View/Tree need it for the macOS Page Up/Down keys.
  Chain anything else on the returned element: `.OnActivate(fn)` (Enter + double click), `.ScrollTo(i, s.Start)`, `.Visible()`,
  `.ContextMenu` on the element, `.Style(...)` etc. Do not chain `.SelectionColor`/`.RowStyle` (View sets them).
- `Item.Leading/Trailing/Content/Actions`: `func(c *ui.Context)` -> `func()`.
- `Item.Drop func(row ui.Element) bool` (called each frame) -> `func(row ui.Element) func() bool`: called once at mount with the
  row's element; attach `row.OnDrop/OnDragOver/OnFileDrop` there and return a reader of "a drag is over" (e.g. `over.Get` of a
  signal set in OnDragOver). The row shows `p.List.Drop` while it returns true. Caller: workspace/filetree/view.go.
- `Item.OnClick/OnDoubleClick/OnAuxClick/Menu`: same types. They go on the list row's element (so a click still chooses
  the row); a double click runs OnDoubleClick (not OnClick) when set; middle click runs OnAuxClick.
- `State`: `Selected bool`, `Hovered bool` removed; `Focused bool` -> `func() bool`; `Width float32` -> `func() float32`;
  new `Row ui.ListRow` (the row of a custom `ui.List`; zero outside a list); `Depth`, `Branch`, `Open`, `Guides` unchanged.
  Selected comes from `Row.Selected()`, hover is a style state. Custom lists (gitui scmgraph/logview, picker results):
  ```go
  var l *ui.ListElement[entry, string]
  width := ui.NewSignal[float32](0)
  l = ui.List(rows, entryKey, func(e entry, r ui.ListRow) {
      list.Row(list.State{Row: r, Focused: func() bool { return l.FocusWithin() }, Width: width.Get}, item(e))
  }).Select(chosen).SelectionColor(s.Transparent).RowHeight(token.RowHeight.Px()).OnWidth(width.Set)
  ```
  `SelectionColor(s.Transparent)` is needed or MyGo paints its accent under the row. A KeepFocus list (picker) passes
  `Focused: func() bool { return true }`. Standalone rows (no list): `list.Row(list.State{}, it)` as before.
- `Row(c, s, it)` -> `Row(st, it) ui.Element` (returns the inner row, not the list row).
- `ObserveWidth(c, el) float32` -> `ObserveWidth(el) func() float32` (from `el.Size()`, read it in a binding/memo/handler).
  Callers: prefs/settings.go, prefs/keys.go, gitui/scmgraph.go (scmgraph: prefer `l.OnWidth(width.Set)` as above).
- `Outline(el, color)` -> `Outline(color s.Color) s.Attr` (border bundle, empty when alpha is 0). Caller chrome/tabs.go:
  `tab.Style(s.Background(p.List.Hover), list.Outline(p.List.HoverOutline))`.
- `Spans(label, matches, color, highlight s.Color)`: unchanged signature (now style colors). `Style` colors are `s.Color`.
- Unchanged: `Rows(n, func(i) Item)`, `Skeleton(label, n, func(i) Item)` (index-based, static), `AccessName`, `Pill`,
  `TitleShare`, `SkeletonRows`.

## Examples
Flat list, rows in a memo:
```go
type change struct{ Path string; Status token.GitStatus }
rows := ui.NewMemoFunc(func() []change { return g.changes(status.Get()) }, nil)   // or a signal / func() []change
chosen := ui.NewSignal("")
list.View(rows, func(c change) string { return c.Path },
    list.ViewOptions[change, string]{Label: "Changes", Select: chosen, Empty: func() { feedback.Empty(...) }},
    func(c change) list.Item {
        return list.Item{Label: filepath.Base(c.Path), Icon: icons.File, Git: c.Status,
            OnDoubleClick: func() { open(c.Path) }, Menu: func(m *ui.Menu) { menu(m, c.Path) }}
    }).OnActivate(func(c change) { open(c.Path) })
```
Tree:
```go
open := ui.NewSet[string](root)        // keep on the model; read open.Has(p) in bindings
chosen := ui.NewSignal("")
list.Tree(func() []string { return t.roots.Get() }, func(p string) string { return p }, t.children,
    list.ViewOptions[string, string]{Label: "Files", Select: chosen, Expanded: open},
    func(p string) list.Item { return list.Item{Label: filepath.Base(p), Leading: func() { ... }} })
```
Flat "tree" (`Tree: true` in View): rows get RoleTreeItem, Level(Depth+1), Expanded(Open), the twistie from Item.Branch/Open;
the feature toggles open state itself (OnClick) and must put Open into T so the row remakes.

## Patterns
- Row look: one `s.Dynamic` switching 4 bundles made at mount (idle with `s.Hover`, selected, active, drop).
- Row actions: `.Group()` on the row; actions box `s.Invisible(true), s.Collapse(true), s.GroupHover(shown)` plus
  `s.When(active, shown)`: hidden actions take no room, no pointer and no accessibility node (as 0.10 did not build them).
- Width fitting (description hide, pill compaction, tooltip extras) reads `State.Width` in bindings; pills rebuild with
  `ui.DynamicOn(fit, ...)` keyed on a comparable fit result.
- Tree guides: `row.Draw` + `ui.Effect` calling `Repaint` on tree hover / focus; flat guides draw with no effect.

## Behavior not kept / changed
- None found in tests. Twistie no longer animates its turn (design rule 8; 0.10 Rotate may have eased).
- MyGo's tree arrow box (`TreeRow.Arrow`) is used as the twistie: a click on it opens/closes without choosing the row,
  Option-click opens all inside (MyGo behavior).

## Open
- docs/design.md "### list" still documents the 0.10 `View(c, &state, n, ...)`/`Tree(c, &outline, ...)` API; its owner should update it.
- A View inside a KeepFocus list setup is not supported (rows would show inactive); the picker uses custom `ui.List` rows.
