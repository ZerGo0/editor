# Wave 7: internal/search/finder

Package done: internal/search/finder. `go vet -gcflags=-e` clean, `go test` passes (58 tests, also with -race and -count=4), gofmt clean,
`go tool mygo vet` clean, golangci-lint clean, TestDesignRules passes, no `TODO(mygo 1.0)`.

## Exported API changes (old -> new)
No signature changed. Semantics that callers must follow:
- `(*Dialog).View()`, `(*RecentFiles).View()`, `(*FindWindow).View()`: call ONCE in a view body. Dialog and RecentFiles mount their
  picker while open (`ui.Show` on an open signal); they no longer return early per frame.
- `(*Dialog).IsOpen()`, `Tab()`, `Query()`, `(*RecentFiles).IsOpen()`, `(*FindWindow).Count()` read signals with `Get`: tracked in
  bindings/memos/Watch (badge: w.search.find.Count follows new results). In a view body wrap them in a binding.
- `Open`, `OpenReplace`, `Close`, `Restore`, `Changed`, `IndexChanged`, `Show`, `Clear`, `Next`, `Prev`: call from handlers/Watch
  (they write signals). `Snapshot` peeks.
- `Restore(State)` maps an empty `Scope` to `ScopeProject` (0.10 did this the first time the Text tab showed), so a later
  `Snapshot` has `Scope: "Project"`.
- `Env.Host.Update` is still the path for goroutine results (the workspace's post); finder writes signals inside it.
- Unchanged: `State` (JSON), `FindResults`, `FileNode`, `NewFileNode`, `FileItem`, `MatchItem(p, m)`, `ReadPreview`, `Location`, `OpenOptions`, `ToolWindow`, `Env`.

## Patterns
- Live options are signals on the model (`options` in state.go), the JSON `State` is built/applied by `state()`/`set()`.
- Background streams keep plain fields plus a revision signal (`textRun.rev`, bumped by `changed()`); bindings call `r.live()` before reading
  the fields; a `ui.Watch` on the revision runs the old per-frame "version changed -> compose".
- One `ui.Watch` on {tab, searchKey} replaces 0.10's per-frame `if searchKey() != searched { refresh() }`; tab clicks in `picker.Tabs`
  (which write the tab signal) reset `moved` and apply the query prefix there.
- Query field remounts per tab (`ui.DynamicOn(d.Tab, ...)`: placeholder/multiline/toggles are read once); its label follows with
  `in.Label(d.label)` after `picker.Query(ui.Untrack(d.label), ...)`; the element goes into an `OwnedWrite` signal for `ResultsOptions.Input`.
- Delayed busy (SpinnerDelay): `ui.Watch(busy)` + `c.After` setting a signal (progress.go, preview.go).
- Empty state that keeps the last settled message while a new search runs: `ui.DynamicOn` whose key func returns the previous title while busy.
- Tests: `ui.OnFrame` in the tester view records per-frame shots; double click = `tt.PressButton(p, 0, 2)` + `ReleaseButton`
  (two `tt.Click` are two single clicks in 1.0); modifiers with `tt.HoldModifiers`; fixture cleanup asserts no Untracked/OwnedWrites/StaticEffects.

## Behavior not kept / changed
- Reopening the dialog no longer selects the old query (0.10 `SelectAll` on open unless the seed was a mode prefix). The caret is at the end,
  so typing appends. `picker.Query` returns a plain `ui.Element`, and MyGo 1.0 has no select-all on it. Fix in picker: add
  `QueryOptions.SelectAll bool` (call `SetTextSelection(0, math.MaxInt)` on the concrete field at mount) or return the concrete field; then
  finder sets it on Open (removed `modePrefixes` held the "not a mode prefix" check: `>`, `@`, `#`, `:`, `%`, `?`).
- The Alt+Cmd+C/W/R/P toggle shortcuts are registered for the whole dialog (picker reads Shortcuts once) and do nothing off the Text tab
  (P only with the replace field shown). 0.10 did not register them there, so the key was not taken.
- Switching tabs remounts the query field (AutoFocus, caret at end) instead of keeping the same widget.
- Preview loading delay uses the window clock (`c.After`); the `preview.now` test hook is gone (tests use `tt.Advance`).

## Open
- picker select-all option (above). Added to followups.md.
