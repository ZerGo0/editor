# Wave 5: internal/findwidget

Package done: internal/findwidget. `go vet -gcflags=-e` clean, `go test` passes (20 tests), gofmt clean, `go tool mygo vet` clean, no `TODO(mygo 1.0)`.

## Exported API changes (old -> new)
- `Shared`: `MatchCase/WholeWord/Regex bool` -> `*ui.Signal[bool]`; `Width int` -> `*ui.Signal[int]`. `History`, `Replaced`, `Steps` unchanged.
  Make it with `findwidget.NewShared()` (a zero Shared panics when used). JSON format unchanged (custom Marshal/Unmarshal; Unmarshal into a zero Shared makes the signals).
  - internal/workspace/findstate.go: `sh := findwidget.NewShared(); sh.Steps = func() []editor.Binding {...}`.
  - internal/workspace/findkeys_test.go: `w.search.widget.MatchCase` -> `.MatchCase.Peek()`; `= true` -> `.MatchCase.Set(true)`.
  - internal/largefile: `s.matchCase()` returns `*ui.Signal[bool]` (`s.Find.MatchCase` or a local signal); findbar_test `&findwidget.Shared{MatchCase: true}` -> `sh := findwidget.NewShared(); sh.MatchCase.Set(true)`; `&Shared{Steps: x}` -> `NewShared()` + `sh.Steps = x`.
- `(*Shared).Step(pressed func(ui.Modifiers, ui.Key) bool) (backward, ok bool)` -> `Step(mods ui.Modifiers, key ui.Key) (backward, ok bool)`. Nil receiver still uses the editor's default steps. Call it from a key handler:
  `el.OnKey(func(k ui.KeyEvent) bool { if backward, ok := s.Find.Step(k.Mods, k.Key); ok { s.search(backward); return true }; return false })` (largefile/findbar.go).
- `Field(c, label, value *string, o) (ui.Element, Submit)` -> `Field(label, value *ui.Signal[string], o) *ui.TextAreaElement`.
  New `FieldOptions.OnSubmit func(Submit)` gets Enter / ShiftEnter / AltEnter / CmdEnter (Ctrl+Enter still inserts a newline inside Field).
  `FieldOptions.Error`: `string` -> `func() string`; `Disabled`: `bool` -> `func() bool` (nil = none). `Toggles`, `AutoFocus`, `History` unchanged.
  Escape is not handled by Field: add `in.OnKey` for Escape (largefile closeFind). Focus on open: `AutoFocus: true` when the field mounts on open, or keep the element and call `in.Focus()` from a handler/Watch.
  Callers: internal/largefile/findbar.go, internal/search/finder/replaceview.go (`switch submit` moves into `OnSubmit`).
- `Button.Clicked(c, disabled bool) bool` -> `Button.Render(disabled func() bool) ui.Element`; chain `.OnClick(fn)`. Static: `nil` (enabled); `func() bool { return !d.canReplace() }`.
- `Button.Toggle(c, on *bool)` -> `Toggle(on *ui.Signal[bool])`.
- `Toggles(caseOn, wordOn, regexOn *bool)` -> `*ui.Signal[bool]` each; `PreserveCase(on *bool)` -> `*ui.Signal[bool]`. search/finder/togglekeys.go: `Run: func() { on.Set(!on.Peek()) }`.
- `Render`, `ForEditor(st, sh)`: same, without the context; they match `editor.State.RenderFindBar` / `DiffState.RenderFindBar` (`func(bar ui.Element, f *editor.FindBar)`).
- Unchanged: `ToggleMods`, `ToggleKey`, `History`, `Submit` constants, the `Button` values.

## Patterns
- A RenderFindBar function runs on every open (the editor builds it inside `ui.Show(findOpen)`), on the same `bar` element. Handlers on `bar` would pile up (OnKey chains), so put key handlers on an inner element the render makes, and give `bar` constant styles only.
- The editor focuses only a field given to `f.QueryInput`, which needs a `*ui.TextInputElement`. A custom field (here a TextArea) uses AutoFocus + `SetTextSelection(0, n)` at mount; Enter goes through OnTextKey; Escape left by the field reaches the editor's bar handler and closes the bar.
- Match count as a signal: a memo that reads `f.Query()`, `f.Status()`, `f.Invalid()` and then calls `f.Matches()` (Status changes whenever the count does).
- Shared options win over the editor's: `ui.Watch` on the pair (shared, editor signal) and set the editor's when they differ (0.10 copied them every frame).
- Tests: `tt.Focused("Find")` is true when the editor text has the focus (the bar is labeled Find and the walk goes up to the focusable editor). Check the field instead: `tt.AccessByRole(ui.RoleTextField, label)` and `.Focused`.
- The bar gets `ui.RoleToolbar` again (0.10's editor gave Toolbar; 1.0's gives Group).

## Behavior not kept
- Running Find again (Cmd+F, menu) while the bar is open and the text has the focus no longer moves the focus to the query and selects it. The 1.0 editor focuses only the element given to `FindBar.QueryInput(*ui.TextInputElement)`; the query field is a multi-line TextArea, and a TextInputElement cannot be made from it (unexported field). The first open still focuses the query and selects it. Fix needs MyGo to accept an Element/TextAreaElement in QueryInput (or expose the focus request), or a one-line field (which drops multi-line queries).

## Open
- Callers still on the old API: internal/largefile/findbar.go (+ test), internal/search/finder (view.go, replaceview.go, togglekeys.go), internal/workspace/findstate.go, findkeys_test.go.
