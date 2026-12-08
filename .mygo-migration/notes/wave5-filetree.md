# Wave 5: internal/workspace/filetree

Package done: internal/workspace/filetree. `go vet -gcflags=-e` clean, `go test` passes (21 tests, also with -count=3), gofmt clean, `go tool mygo vet` clean, no `TODO(mygo 1.0)`.

## Exported API changes (old -> new)
- `(*Tree).View(c, h) ui.Element` -> `View(h Handlers) ui.Element` (sidebar.go already calls it so). Call it once in a view; it binds itself to the model.
- Everything else keeps its signature: `New`, `Expanded`, `TopRow`, `ScrollToRow`, `IsDir`, `Invalidate`, `InvalidateAll`, `Selected`, `SelectedPaths`, `Targets`,
  `Reveal`, `Expand`, `CollapseAll`, `SetIgnored`, `IsIgnored`, `SetClipboard`, `Clipboard`, `ClearClipboard`, `StartRename`, `StartCreate`, `Editing`,
  `CancelEdit`, `Focus`, `StartFind`, `Finding`, `SetGit`, `StatusOf`, history (`Record`, `PushUndo`, ...), `Handlers`, `Paths`, `Ignored`.
- Semantics: the model state is now signals/sets made in `New` (expanded `*ui.Set`, selection `*ui.Signal` + `*ui.Set`, edit, find, clipboard, git, ignored,
  a generation signal for the directory cache, and a memo of the shown rows). The getters (`Selected`, `SelectedPaths`, `Targets`, `Clipboard`, `Editing`,
  `Finding`, `IsIgnored`) read them tracked, so a caller's binding or memo (command enablement, toolbar) follows them. Call setters on the UI thread (as before).
- `New` makes a memo: call it from a handler or at startup (app.openProject does), not inside a component body, or the memo goes with that component.
- `Focus()`, `Reveal()`, `StartRename()`, `StartCreate()` work while the view is not mounted: the focus, choice and scroll apply when it mounts (as the 0.10 flags did).
- `Handlers.Marker` is called inside the tree's row computation: the counts follow it only if it reads signals (workspace's problem counts must be signals).

## Patterns
- `list.Tree` over a memo snapshot of the shown structure (`roots`, `kids` per folder: nil for files, non-nil for folders; closed folders get an empty slice), with a
  `decorate` step in the roots/children funcs that adds per-row data (label/matches, muted, git, editing, marker) into the row value T. Rows remake when T changes.
  Our own walk (`snapshot.order`/`index`) matches the tree's, so `DragRows` indexes and `ScrollTo` rows come from it.
- Folder icon open state: `ui.DynamicOn(func() bool { return open.Has(p) }, ...)` in `Item.Leading` (no row remake on expand).
- Folder drop target: `Item.Drop` attaches `row.OnDrop[Paths]`, `row.OnDragOver[Paths]` (writes a local signal it returns), `row.OnFileDrop` (only with Handlers.Import).
- Tree keys: `tree.OnKey` runs before MyGo's own tree keys, so Enter (rename), Space, Cmd+Down, Delete, Cmd+C/X/V and Escape are taken first; arrows, Shift+arrows,
  Cmd+A, Home/End, type-ahead and Page Up/Down (list.pageKeys) are MyGo's.
- Inline editor over a row: `ui.AttachTo(slot, ui.Placement{Side: ui.SideBottom, Align: s.Start, Offset: -token.RowHeight.Px(), EdgeMargin: -1, MatchWidth: true}, ...)`
  puts a 26 px field and its error line over the 22 px row without being clipped or covered by the next rows (what the 0.10 absolute overlay did). Keys of the field do not
  reach the tree (a layer root has no parent).
- Commit on blur: `ui.Watch(in.Focused, func(on, was bool) {...})` (also selects the stem on first focus); validation: `ui.Watch(value.Get, ...)`.
- Tests: a double click in the Tester is `tt.ClickAt(p)` then `tt.PressButton(p, 0, 2)` + `tt.ReleaseButton(p, 0)` (`ClickAt` always sends Clicks: 1).

## Behavior changed / not kept
- A rename/create committed by focus loss (click elsewhere, Tab) no longer pulls the focus back to the tree; Enter and Escape still return it (Escape with returnFocus calls Leave).
  0.10 refocused the list after any commit, which stole the focus from where the user clicked.
- A rename row scrolled out of view unmounts its field; the focus loss then commits the edit (0.10 stopped drawing the field and kept the edit open).
- The rename field is drawn in an overlay layer: it is not clipped by the Explorer pane when its row is partly scrolled out at the top.

## Open
- None in scope. TestDesignRules (internal/design) could not run: internal/design/chrome does not compile yet. The scope uses no raw colors, numbers in visual setters, raw widgets or theme reads.
