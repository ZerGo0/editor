# wave8: internal/multidiff

Done: internal/multidiff (only this directory). go vet -gcflags=-e, go test (count 5), gofmt, golangci-lint, go tool mygo vet: clean. No TODO(mygo 1.0) left.

## Exported API changes (callers must migrate)

- `(*View).Render(c *ui.Context, o Options)` -> `Render(o Options)`. Call it once in the build of the view (it uses `ui.Current()`). It makes the toolbar, the tree split and the stack.
- `Options.Toolbar func(c)` -> `func()`. `Options.Busy bool` -> `func() bool` (read a signal, for example `t.loading.Get`).
- `Entry.Frame` is gone. Use `Entry.Mount func(d *editor.DiffState, e *diffmode.Engine)`: it runs once each time the diff view of the file mounts, after Configure, in the scope of the mount. Put `ui.Watch` there. gitui/patchtab:
  `Mount: func(d, eng) { ui.Watch(func() bool { return ops.enabled() && !eng.Filtered() }, func(on, _ bool) { d.HunkActions = on; d.Refresh() }) }` (ops.enabled must read signals).
- `Entry.SelectionActions func(c, d, s) bool` -> `func(d, s TextSelection, done func())`. It builds once for each shown selection. Call `done()` in a button handler to hide the bar (it replaces "return Clicked()"). reviewui/notes.go must change.
- `Entry.Actions func(c)` -> `func()`. `Entry.Section func(c)` -> `func()`.
- `Entry.Annotations` is followed with `ui.WatchFunc`: it runs again when a signal it reads changes, and when SetEntries replaces the entry. The result goes to `d.Annotations` with `d.Refresh()`.
- `Options.Configure` runs once for each diff mount (and for the loading skeleton). See open problems for live settings.
- `Layout()`, `Tree()`, `Top()`, `CurrentPath()`, `Focused()` are tracked reads (signals). Callers that persist layout and tree use `ui.Watch(func() T { ... v.Layout() ... }, save)` in place of reads before and after Render.
- `Entry.Live` is called inside a tracked compute: if it reads a signal, a new live buffer drops and reloads the diff. Without a signal, the change shows only at the next entry, whitespace or build change.
- Unchanged: New, SetEntries, Entries, SetLayout, SetTree, Reveal, RevealPath, Focus, Step, Caret, File, Held, Close, Stats, NewMemory, Memory, Note, NewSideLine, CountUnknown, LargeDiffBytes, LargeDiffLines, MaxHeld, TextSelection, Viewed.

## Patterns used

- The stack is `ui.List(v.items, key, row)` with `.Header` for file headers and sections (sticky, pushed away by the next header) and `TrackScroll(v.scroll)`. Only the rows near the view are made (virtual list, overscan 2 rows). `MaxHeld` eviction is kept.
- Rows: header and section items carry the SetEntries generation (they rebuild on SetEntries). Body items carry only key and *File, so a mounted diff stays mounted across SetEntries.
- Per file: `File.rev` signal. A driver `ui.Watch` on (rev, whitespace mode, live buffer, build tick) loads, sets the source and builds (at most 2 builds per frame; a posted tick retries). The body is `ui.DynamicOn(bodyKey)` over note / large / failure / media / loading / empty / diff (state, texts, layout).
- Engine: `ui.DynamicOn(engine, eng.Follow)` while the body is mounted.
- Scrolls: reveal and navigation use `list.ScrollTo(headerRow, s.Start)` in a posted function, and an absolute marker element with `ScrollIntoView` inside the diff for hunks and find matches.
- Find bar: the editor places the find box at the top of the shown part. The bar is moved below the sticky header with `s.Y(func)` (a pose). MarginTop did not reflow inside the editor's placed box.
- Positions inside the list: use `el.LocalToWindow` (the list scrolls with a pose; LayoutBounds is not scrolled). In tests, `Tester.Find` gives the unclipped rect; access bounds are clipped.

## Behavior not kept

- The selection actions bar shows when the pointer is released, not during the drag.
- Toggling the tree (or the tab width crossing the tree threshold) remounts the stack and the visible diffs. File state stays in *File; the scroll stays in the ScrollState.
- Overscan is 2 rows beyond each edge (ui.List) in place of half a screen.
- The scroll thumb can move back by a few DIPs while rows are measured: ui.List estimates unmeasured rows with the average measured height (the old stack estimated each file by its line count).
- `Focus()` gives the focus to the first mounted diff from the top file down (before: the first diff built in row order).
- During a whitespace rebuild that waits for the build budget, the old diff stays in place of the placeholder.

## Tests changed (intent kept)

- Rig: no per-frame hook. Options.Post uses `ui.Current().Post`. `ui.TakeTurn(t)` after each `t.Parallel()`.
- Tester.Scroll takes a Point; positive dy scrolls down. Tests that scrolled with negative values now pass positive values.
- TestTreeFilterShowsTheRowsOfTheTextInTheSameFrame: after each typed character (one frame), no tree item of an older filter shows (was: an onFrame hook that compared built and filter).
- TestScrollBarOnlyMovesForwardWhileScrollingDown: 1% slack on the thumb ratio, and a new check that the top file never moves back.
- TestStackedDiffRowsGrowWhenWrappingTurnsOn: wrap applies at the next mount; the test switches the layout to remount.
- TestFindRevealsAMatchOutOfView: the diff top comes from Tester.Find (unclipped).
- TestViewedCollapsesAndIsRememberedPerContent: clicks the Viewed box inside the header of the first file (the pinned header is last in tree order).
- TestTreeCompactsSingleChildFolders: compares name, path, depth, dir, entry (treeRow has more fields).

## Open items

- Live editor settings: `d.Wrap` set and `d.Refresh()` on a mounted FitContent diff does not re-wrap (MyGo beta.6). A settings change needs a remount. The workspace must expose settings as signals (see followups) and multidiff would need a remount key for them.
- Callers: gitui (patchtab, persist), prui/review, reviewui (notes, tab) must migrate to the API above.
- E2E suite not run in this wave.
