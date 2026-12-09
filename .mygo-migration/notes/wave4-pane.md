# Wave 4: internal/design/pane

Package done: internal/design/pane. `go vet -gcflags=-e` clean, `go test` passes (5 tests), gofmt clean, `go tool mygo vet` clean, no `TODO(mygo 1.0)`.

## Exported API changes (old -> new)
All functions lost the `c *ui.Context` argument.

### Sash
- `Sash(c, o) (ui.Element, SashResult)` -> `Sash(o SashOptions) ui.Element`. New required field `SashOptions.OnResize func(SashResult)`.
  It runs on: press (`Held: true`), each pointer move while held (`Held: true, Delta` = move since the last event), release (`{}`),
  double click and Enter (`Reset: true`), arrow keys (`Delta: +/-token.SashKeyStep`, Held false). `SashResult` is unchanged.
- Caller migration: `sash, r := pane.Sash(o); sash.Left(0)...; p.resize(r, ...)` ->
  `pane.Sash(pane.SashOptions{Label: l, OnResize: func(r pane.SashResult) { p.resize(r, ...) }}).Style(s.Left(0), s.Top(0), s.Bottom(0))`.
  Read the current size in the handler (`el.LayoutBounds()` or a `Size().Peek()`), not in the view body. Callers: internal/workspace/symbolnav/peek.go (2),
  internal/findwidget/widget.go, internal/gitui/logcolumns.go (also drop `c.Key`, `c.Invalidate`; write the widths to a signal).

### Split
- `Split(c, st *SplitState, size *float32, o, first, second)` -> `Split(st *SplitState, size *ui.Signal[float32], o SplitOptions, first, second func()) ui.Element`.
- `SplitOptions.Hidden`: `*bool` -> `*ui.Signal[bool]`. Split writes `size` and `Hidden` as the user drags; the caller owns both signals (save them in the session from the signals).
- `SplitState` stays (zero value is fine, one per split as before); `Total()` still works and reads untracked, so call it from handlers.
- Callers: internal/workspace/resize.go. `w.sidebarWidth`/`w.sidebarHidden`, `w.tools.panelPercent`/`sidePercent` become signals. `panelSplit` builds a local
  `hidden` each frame and syncs it back to `panelOpen`: make it one signal (or `ui.Watch` the Hidden signal and call `setPanelOpen`). `nodeSplit` passes `&n.Percent`
  (a plain `layout.Node` field): it needs a `*ui.Signal[float32]` per node (e.g. kept beside `groupSash`, written back to `n.Percent` with `ui.Watch`).
  Panel/sidebar structure that depends on `panelRight` must be in `ui.DynamicOn` (Split takes Vertical/Percent once).

### Stack
- `StackState{Collapsed map[string]bool; Weights map[string]float32}` -> `StackState{Collapsed *ui.Signal[map[string]bool]; Weights *ui.Signal[map[string]float32]}`.
  Make it with `pane.NewStackState()` (a zero StackState panics). The maps are copy-on-write: never change a map in place; `Set(maps.Clone(...) + change)`.
  Equality is `maps.Equal`, so setting an equal map does nothing. A nil map is accepted.
- `Stack(c, st, panes)` -> `Stack(st *StackState, panes []Pane)`.
- `Pane.Count`: `int` -> `func() int` (nil = no badge); `Pane.Busy`: `bool` -> `func() bool` (nil = idle). `Pane.Actions`/`Body`: `func()`. `Title` stays a string, read once.
- Callers: internal/workspace/sidebar.go (sync `w.tools.openEditors`/`explorerCollapsed` with the Collapsed signal through `ui.Watch`, not per frame),
  internal/workspace/github.go (`Count: w.prs.Badge` etc. as funcs that read signals; `RunPullRequests` sets Collapsed with a cloned map),
  internal/workspace/editorstate.go `trackPaneSizes` (load into a map, then `s.Weights.Set`; Track returns `s.Weights.Peek()`), internal/gitui/scm.go (`Busy: g.graph.loading` -> func), workspace.go fields.

### Header, Section, ViewTitle, Toolbar, Separator
- `Header(c, title, open *bool, o)` -> `Header(title, open *ui.Signal[bool], o)`; `Section(c, title, open *bool, o, body func(c))` -> `Section(title, open *ui.Signal[bool], o, body func())`.
- `SectionOptions.Count`: `int` -> `func() int`; `SectionOptions.Busy`: `bool` -> `func() bool`; `Actions`: `func()`. Caller: internal/design/gallery.go (`&g.sectionOpen` -> signal, `Count: 2` -> `func() int { return 2 }`).
- `ViewTitle(title, o)`, `Toolbar(label, children func())`, `Separator(vertical)`: only the context argument went. `TitleOptions` unchanged (`Busy` stays a bool, no caller sets it).

## Patterns
- Show-on-hover actions: header row `.Group()` and the toolbar gets `s.Of(s.Opacity(OpacityHidden), s.GroupHover(s.Opacity(OpacityFull)), s.GroupFocusWithin(s.Opacity(OpacityFull)))` (section.go `revealActions`).
- A drag that can unmount or move its own handle (Split snap-hide): keep the handle one persistent element (`.Hidden(func)` + a bound `s.Margin(func() s.Edges)`), and switch only the panes with `ui.Show`.
- Layout read from bindings: `el.Size()` readers in `s.Dynamic(func() s.Attr {...})`; apply a style that reads several siblings' sizes after all siblings exist (stack.go second loop).
- Drags accumulate from the press (Split `want`, Stack `sashDrag`), so several moves between two frames do not lose distance.

## Behavior not kept / notes
- None found. Hidden split panes still unmount (as in 0.10, where they were not built); the sash stays mounted during a drag so a snap-hide and drag back works in one gesture (test passes).
- Sash press focuses it (engine default for Focusable); hover, focus-visible and held all light it with Accent.Focus as before.

## Open
- None in scope. TestDesignRules (internal/design) not run: the design root package (gallery.go) is not migrated yet.
