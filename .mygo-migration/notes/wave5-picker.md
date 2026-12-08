# Wave 5: internal/design/picker

Package done: internal/design/picker. `go vet -gcflags=-e` clean, `go test` passes (19 tests), gofmt clean, `go tool mygo vet` clean, no `TODO(mygo 1.0)`.

## Exported API changes (old -> new)
All functions lost the `c *ui.Context` argument. Nothing returns per-frame results any more: results come through callbacks.

### Dialog
- `Dialog(c, DialogOptions{Label, ID, ...}, body) (closed bool)` -> `Dialog[L ui.StringValue](label L, o DialogOptions, body func())` (no return).
  The dialog shows while the component that calls it is mounted: wrap it in `ui.Show(open, ...)`.
- `DialogOptions.Label` -> the first argument (a string, func or signal; finder: `d.label` as a func so it follows the tab/query).
- `DialogOptions.ID` removed (it only keyed the element and focus.Return).
- New `DialogOptions.OnClose func()`: runs on Escape, a press outside the panel, and the window going inactive (the old `closed == true`).
  Finder: `OnClose: func() { if !d.confirm.Peek() { d.Close() } }`.
- `DialogOptions.Layout`: `*Layout` -> `*ui.Signal[Layout]`. The dialog writes it as the user resizes/moves, and writes back X/Y clamped into the window.
  `Layout` stays a plain comparable struct (JSON as before): keep a signal on the model, `Restore` does `layout.Set(st.Layout)`, `Snapshot` reads `layout.Peek()`.
- `DialogOptions.Shortcuts` unchanged (OverlayShortcut on the backdrop). `WindowKeys`: `Watch(back)` and `Run()` are called ONCE at mount inside the modal backdrop
  (Run must register handlers there, e.g. ui.Shortcut, not poll per frame).
- Focus return: native (Modal()); focus.Return is gone.

### Layout
- `(l *Layout) Grip(el)` -> `Grip(layout *ui.Signal[Layout], el ui.Element) ui.Element`. Drag moves, double click centers. Finder:
  `picker.Grip(d.layout, picker.Header(...))`.

### Header, Tabs
- `Header(c, left, right)` -> `Header(left, right func()) ui.Element`.
- `Tabs(c, label, selected *int, tabs)` -> `Tabs(label string, selected *ui.Signal[int], tabs []Tab) ui.Element`. Finder: tab becomes a `*ui.Signal[int]`
  (or `ui.Watch` it and call `setTab`).

### Query
- `Query(c, label, query *string, o) Keys` -> `Query(label string, query *ui.Signal[string], o QueryOptions) ui.Element` (returns the text field element).
- New `QueryOptions.OnKeys func(Keys)`: called once per key with ONE flag set (Up, Down, PageUp, PageDown, Next, Previous, Side, Submitted, Older, Newer),
  and with `Changed` after each user edit (OnChange; app writes to the signal do not report Changed). The old `handleKeys(k picker.Keys)` switch works as is:
  `OnKeys: d.handleKeys`.
- `QueryOptions.Handle *ui.Handle` removed: use the returned element (`.Ref`/keep it in a `*ui.Signal[ui.Element]`). SelectAll is gone in MyGo 1.0; there is no
  common method on ui.Element. Callers that selected all on open can call `SetTextSelection(0, math.MaxInt)` only on the concrete field type; if they need it,
  ask the picker owner to add an option (not added: no caller in scope).
- `QueryOptions.Error`: `string` -> `func() string`; `Busy`: `bool` -> `func() bool` (progress bar shown with ui.Show).
- `Multiline`, `TabMovesFocus`, `NoAutoFocus`, `Placeholder`, `Toggles`, `Actions` are read once: remount Query (ui.DynamicOn on the tab) when they change.

### Results
- `ResultsState` is made with `NewResultsState()` (a zero value panics). `Selected int` -> `Selected *ui.Signal[int]` (-1 = none; it is the list's Select signal).
- Rows live in the state: `Clamp(rows)`, `SelectFirst(rows)`, `Reset(rows)` set them (same meaning as before). `Move(delta)` scrolls the row into view; `Current()` unchanged.
- `Results(c, s, rows, o) int` -> `Results(s *ResultsState, o ResultsOptions)` (no rows argument, no return). Call `s.Clamp(rows)` where the rows change.
- New `ResultsOptions.OnAccept func(i int)`: the old return value (a click, or a double click with no modifiers when OnSelect is set). Selected is set before it runs.
- `ResultsOptions.Empty`: `func(c)` -> `func()`; `Input *ui.Handle` -> `Input func() ui.Element` (read in an Effect: pass a signal's Get to follow a remounted field);
  `Busy bool` -> `func() bool` (the status count holds while busy). `OnSelect`, `Label`, `Rows`, `Fill` unchanged.
- Gallery: `rows := picker.NewResultsState(); rows.Clamp(galleryPickerRows); picker.Results(rows, picker.ResultsOptions{...})`.

### Preview
- `Preview(c, st *editor.State, o)` -> `Preview(st func() *editor.State, o PreviewOptions) ui.Element` (nil func = no state).
- `PreviewOptions.Title`, `Message`: `string` -> `func() string`; `Busy`: `bool` -> `func() bool`; `Layout`: `*ui.Signal[Layout]`; `Results` unchanged.
  The body remounts (ui.DynamicOn) when the state, busy or the message changes. finder/preview.go: make st, title, message, pending signals; the
  `c.After(SpinnerDelay...)` wake-up becomes a `c.After` that sets a "busy" signal.

## Patterns
- Results is a custom `ui.List` keyed by row index (entry{index,row,place,count}); headers use `.Header(fn)` (sticky, skipped by keys and clicks).
  Rows: `list.Row(list.State{Row: r, Focused: func() bool { return true }}, it)`; role/label/position go on `r.Element()`.
- Drags: OnPointer on a KeepFocus element; edges and splitter accumulate from the press (start bounds read with LayoutBounds at press); the grip moves by
  the step since the last move, so the clamp to the window behaves as before.
- Clamp-and-write-back: a memo of the clamped layout plus `ui.Watch(memo.Get, layout.Set)`.
- Query keys: one OnTextKey handler for both TextInput and TextArea (generic `editable[T]` in linekeys.go).

## Behavior not kept / changed
- The rows are reported to assistive technology as list items: MyGo maps RoleOption on a list row to RoleListItem. The test now looks for RoleListItem
  (position and selected state are the same). Header rows are headings on the list row itself.
- Edge resize and the preview splitter accumulate from the press (size at press + total move), not frame by frame; the result is the same except that a drag past a limit must come back past it before the size changes again.

## Open
- None in scope. TestDesignRules (internal/design) not run: the design root package does not compile yet.
