# Wave 6: internal/design/quickinput

Package done: internal/design/quickinput. `go vet -gcflags=-e` clean, `go test` passes (14 tests, 3 new), gofmt clean, `go tool mygo vet` clean, no `TODO(mygo 1.0)`.

## Exported API changes (old -> new)
- `View(c, label, s *State, items []Item, o) Result` -> `View(label string, st *State, items func() []Item, o Options)` (no return).
  The quick input shows while the component that calls View is mounted: wrap it in `ui.Show(open, ...)`. `items` is read in a memo:
  give a func that reads the signals the rows come from (palette: a `*ui.Signal[[]Item]` filled by the search; static: `func() []Item { return items }`).
  `label` and `Options.Placeholder`/`WindowKeys` are read once: remount (`ui.DynamicOn` on the mode/page) when they change.
  0.10 keyed the backdrop by label, so a new label made a new field; in 1.0 the caller must remount (branches: list page -> actions page).
- `Result` removed. Callbacks in `Options`:
  - `OnAccept func(i int, alt bool)`: Enter (alt=false), Cmd+Enter (`ui.Super`, alt=true), click on a row (alt=false). Never called while nothing is selected. Old `res.Accepted, res.Alt`.
  - `OnAction func(i int)`: the row's `Item.Action` button. Old `res.Pressed`. It does not accept or select the row.
  - `OnClose func()`: Escape, a press outside the panel, the window going inactive. Old `res.Closed`.
- `Options.Busy`: `bool` -> `func() bool` (nil = not busy; progress bar shown with ui.Show). branches: `func() bool { return g.busy.Get() != "" }` (or whatever signal busy becomes).
- `Options.Empty`: `string` -> `func() string` (nil or "" = "No matching results"). branches: a func reading the tags error signal.
- `State`: make it with `NewState()` (a zero State panics). `Query string` -> `Query *ui.Signal[string]`; `Selected int` -> `Selected *ui.Signal[int]` (-1 = none; it is the list's Select signal, clamped to the rows by a Watch).
  Store `*quickinput.State` (palette.state, gitui quickPickState.input, branchesState.input/actions); replace `s.input = quickinput.State{}` with `s.input.Reset("")` or a new `NewState()` before remounting.
  Read the query with `.Get()` in bindings/memos (palette search: `ui.Watch(state.Query.Get, ...)` in place of `p.state.Query != p.searched` + `c.Invalidate()`), `.Peek()` in handlers.
- `(*State).Move(delta, n)`: same signature (n = number of rows); also scrolls the row into view when the list is mounted.
- `(*State).Reset(query)`: same signature; sets Query, selects row 0, scrolls to the top if mounted.
- Unchanged: `Item` (Leading is `func()`), `Action`, `Options.Placeholder`, `Options.WindowKeys` (Watch(back) and Run() called once at mount).

## Patterns
- Rows: `ui.List(memo of entries, key = index)` with `.Select(st.Selected).SelectionColor(s.Transparent).KeepFocus()`; colors follow `r.Selected` through funcs (`s.TextColor(func() s.Color)`, `ui.Spans(func() []ui.Span)`), background through `s.Dynamic` switching two bundles (idle with `s.Hover`, selected).
- Row action shown on select/hover/focus-within: `row.Group()` + box `s.Invisible(true), s.Collapse(true)` with `s.GroupHover(shown)`, `s.GroupFocusWithin(shown)`, `s.When(r.Selected, shown)`.
- Anchor to the command center: `ui.Watch(back.Size().Get, ...)` calls `chrome.CommandCenterBounds()` and writes a placement signal; the panel style is `s.Dynamic` on it.
- Field keys: one `OnTextKey` for Up/Down/Enter/Cmd+Enter; `OnChange` selects row 0.
- Tests: keep the `ui.Element` that `chrome.CommandCenter` returns and read `.Bounds()` after frames (CommandCenterBounds in a view body runs once).

## Behavior not kept / changed
- None found. Focus return is native (focus.Return removed; TestFocusMovesInAtOnceAndReturnsToTheOpener passes).
- The panel position follows window resizes (0.10: every frame). If the command center moves while the quick input is open without a window resize, the panel does not follow (the quick input is modal, so nothing in the title bar should change then).

## Open
- Callers still on the old API: internal/palette/palette.go, internal/gitui/remotepicker.go, internal/gitui/branches.go, internal/design/gallery_test.go (TestQuickInputShot).
- docs/design.md "### quickinput" (line ~276) and the example at line ~40 still document `View(c, ..., &State{}, []Item, ...) Result`; its owner should update it.
