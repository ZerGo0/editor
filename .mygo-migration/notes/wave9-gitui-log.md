# wave9 gitui part 3 (log, branches, remotes, push/sync, stash, shelf, worktrees, submodules, commit flow)

STATUS: STOPPED BEFORE ANY EDIT. I only read files. None of my files was changed by me. The state below is what the migrate tool and part 1 left.

## Fully migrated: none (by me)
## Not started (all of scope)
Files that need real UI work (old API still in them):
- logview.go, logcolumns.go, logdetails.go, logmenu.go: ui.ListState, ui.SplitPercent(&ptr), SplitReset, c.Invalidate, c.Key, Changed(), iconButton/smallButton bool calls, .TextColor/.MaxWidth methods on elements, pane.Sash old form, list.View/Row old signatures. All 4 have TODO(mygo 1.0).
- branches.go, remotepicker.go: quickinput old API (State{} value, View(...) Result). Need quickinput.NewState(), View(label, st, items func, Options{OnAccept, OnAction, OnClose, Busy func, Empty func}), wrapped in ui.Show(open, ...). branchesState/quickPickState fields (open, query, page, spec, tags...) must become signals.
- push.go, remotes.go, shelf.go, worktrees.go, submodules.go: dialogs. Use modal(open *Signal[bool], ...) (open must be a signal), listState[T] signals, boxedList(items, key, ViewOptions, item), dialogButtons(cancel, label, disabled func, ok), button(label, disabled func() bool, onClick). Form fields (field.TextInput, action.Checkbox/Select) take *ui.Signal now. Overlay() runs once, so each dialog must be ui.Show/modal-driven and state reset in place (reopen()), not by assigning a new struct (g.shelf = shelfState{...} orphans bindings). Constructors must be called in initViews (gitui.go): newShelfState, newWorktreeState, newSubmoduleState, newRemotesState, newPushState, newBranchesState, newQuickPickState (to write).
- changemenu.go: 9 Chosen() TODOs -> .OnClick (menu items). Probably small.
- Compile OK as far as I can tell, only mechanical reads already rewritten by part 1: commitflow.go, commitops.go, commitvariants.go, viewcommands.go, rowopen.go, restore.go, history.go (uses g.gate() / s.view(), fine after logState change), refcommands.go, tagcommands.go, remotecommands.go, pushflow.go, sync.go, clone.go, stash.go, worktreecommands.go, namedialogs.go (uses g.log.started/reload). Not verified: compiler stops reporting after the first errors, so more errors may show once the first ones are fixed. Not yet read: commitvariants.go, viewcommands.go, rowopen.go, restore.go, changemenu.go, the 5 test files.
- Tests in scope (commitflow_test, refcommands_test, remoteflow_test, logfit_test, stack_test): not touched; they read old plain fields (g.branches.open, g.log.applied.branch, etc.).

## Design decisions made (not implemented)
- logState: signals for text/author/path/branch filter fields (field.TextInput needs *Signal[string]); applied filter as signal; commits+graph in one signal (like graphData); loading/done/err signals; selection = *Signal[string] OID (like graph cursor); split = *Signal[float32]; details.split = *Signal[float32]; focusList = *Signal[bool] (compare.go sets g.log.focusList.Set(true); small core edit); listWidth via list.OnWidth(width.Set) signal. Row item function runs once per row: put everything the row shows into the entry type T (commit, lane, gw, remotes set, now) and use width signal in bindings for column fitting.
- Pattern to copy for the log list: g.graphList in scmgraph.go (ui.List(entries, key, row) + .Select(cursor).SelectionColor(style.Transparent).RowHeight().OnWidth().RowLabel().NearEnd().EndReached(), list.Row(list.State{Row: r, Focused: ..., Width: ...}, item), OnKey for Enter/copy shortcut).
- Column resize (logcolumns.go): g.layout.Columns is a plain array; needs a signal (or a version signal) so headers/rows follow; persist.go reads it. pane.Sash(pane.SashOptions{Label, OnResize}).Style(...) with r.Reset / r.Delta in the callback.
- persist.go (core) reads g.log.filter, g.log.applied, g.log.split, g.log.details.split as plain fields; persist_test.go, views_test.go (g.log.applied.branch, g.branches.open), pure_test.go (newLogState(nil, ""), logState{}) also need edits when logState changes. List these in the final notes when done.

## Findings / open problems
- Dead code at HEAD: Git.quickPickPopup (remotepicker.go) is never called (not in Overlay at HEAD either), so openQuickPick (fetch/pull/publish remote pickers) shows nothing. Suggest wiring it into Overlay() when migrating; this is a behavior change, report it.
- go build -gcflags=-e ./internal/gitui/ stops reporting after the first batch (about 113 lines; none in branches.go). Use it, not go vet, to list errors: go build -gcflags=-e ./internal/gitui/ > file 2>&1.
- TODO(mygo 1.0) count in my files still: push.go 7, logview.go 18, logcolumns.go 7, logdetails.go 12, logmenu.go 1, remotes.go 2, changemenu.go 9.
- Package state: go build fails also because part 2 files (rebase.go, merge.go, linechange.go, patchtab.go, revisionfile.go, diffscroll.go, conflicts.go, ...) are open; not my scope.
