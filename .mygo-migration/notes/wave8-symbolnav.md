# Wave 8: internal/workspace/symbolnav

Package done: internal/workspace/symbolnav. `go vet -gcflags=-e` clean, `go test` passes (6 tests, 2 new in peek_view_test.go; also -race -count=3), gofmt clean, `go tool mygo vet` clean, TestDesignRules/TestNoMotion pass, no `TODO(mygo 1.0)`.

## Exported API changes (old -> new)
- `(*Peek).View(c, a Anchor)` -> `View(anchor func() Anchor)`. Call it ONCE in the workspace view (not per frame). It mounts the overlay while the peek is open,
  the loading delay has passed (or results came) and `anchor().Area` has a non-zero size. The panel position/size and the results width are bindings on `anchor()`:
  give a func that READS SIGNALS, or the peek stays where it first showed. internal/workspace/peek.go `peekView` must become such a func:
  editor element bounds (keep the editor element, read `el.Size()`/a signal written from `ui.Watch`/`OnFrame`), the editor scroll (`st.ScrollY()` is a plain read in 1.0 editor:
  no tracked scroll; e.g. a signal set from `ui.OnFrame` or from the editor element's OnScroll), `st.LineTop(line)`. The "tab not shown / no editor -> Close()" check of peekView
  must move to a `ui.Watch` (or the handler that changes the tab), as it no longer runs every frame.
- `Visible()` now reads a signal (`Get`): tracked in bindings/memos/Watch (keys.go, surface focus can bind to it).
- `Begin`, `Show`, `Step`, `Close`, `Dismiss`: same signatures; they write signals, call them on the UI thread (handlers, `w.update` posts) as before.
- Unchanged: `New(Env)`, `Env`, `Anchor`, `Result` and its methods, `NewResult`, `SearchTitle`, `Near`, `Kind`, `Mode`, `Action`, `Actions`.

## Patterns
- Delay before showing a loading overlay: Begin sets `waited = delay <= 0` and bumps a `begun` signal; `View` has `ui.Watch(begun.Get, ...)` that starts `c.After(remaining, waited.Set(true))` (cancelled on the next Begin and in OnCleanup).
- Focus on open: Show records a focus target (list or preview); the element that mounts for it calls `AutoFocus()` once (`takeFocus`). The preview editor may mount later (async read), it still takes the focus then.
- Selection as `*ui.Signal[row]` (row = file pointer + match index, comparable, used as key and item of `list.View`); `ui.Watch(selected.Get, syncPreview)` replaces the per-frame sync. Programmatic scrolling (`Step`) uses the mounted `*ui.ListElement` (`ScrollTo(i, 0)`), cleared in OnCleanup.
- Preview state in one comparable struct signal (`previewState{st, loading, message}`) + `ui.DynamicOn` to switch skeleton / empty / editor. Fields of an already-mounted `editor.State` (TextBackgrounds) are followed by `st.Refresh()`.
- Escape: `panel.OverlayShortcut(0, KeyEscape, Dismiss)`; press outside: `panel.OnPressOutside(Close)`; close button `.OnClick(Dismiss)`.

## Behavior not kept / changed
- Results type-ahead: 0.10 gave the list a RowLabel of the trimmed line text (file rows ""), used for type-ahead, while rows were read by their item name. In 1.0 RowLabel is
  both the accessible name and the type-ahead text, so the list keeps the default (item access name: "a.go, 2", "line 3: ..., Definition") to keep the names the workspace
  tests check. Type-ahead now matches those names.

## Open
- Caller internal/workspace/peek.go (and peek_test.go helpers) still on the old `View(c, Anchor)`; see above for the reactive anchor.
