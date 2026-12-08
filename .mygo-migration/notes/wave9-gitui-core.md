# wave9 gitui core (part 1)

State: my files compile (go build -gcflags=-e ./internal/gitui/ prints no error in them). My tests compile (go test -gcflags=-e -c). The package still fails to build because parts 2 and 3 are open. Tests have not run yet.

## Model API (signals on Git; made in newGit / initViews)
- g.phase *Signal[phase], g.openErr *Signal[error]: set openErr before phase. g.ready() tracks phase.
- g.snap *Signal[snapshot] (NewSignalFunc, nil equal). Read with accessors: g.status(), g.opState(), g.branchList(), g.remoteList() (tracked). g.snap.Peek().x in handlers. Change a field in a test: copy the snapshot, set field, g.snap.Set(copy) (see setStatusFiles in views_test.go).
- g.busy *Signal[string], g.tasks *Signal[[]*task] (copy-on-write slices). g.isBusy() is a func() bool for Disabled bindings. task.progress *Signal[taskProgress{phase,line,value}]; t.fraction().
- g.settings *Signal[Settings]: Get in bindings, Peek in handlers/goroutines. g.template *Signal[func() string]; g.templateText() tracked.
- g.clipboard *Signal[string]: set it to copy; Overlay() has a Watch that writes the clipboard and resets to "".
- g.commit (commitState): message *Signal[string], post *Signal[postCommand]; history, recall, draft, templateUsed, field, mounted, wantFocus are plain.
- g.changes (changesState): newChangesState(g.changeEntries). Signals: cursor *Signal[string] (entry key, not index), sel *ui.Set[string], tree, sort, closed, stack pane.StackState (Weights/Collapsed are signals). Methods: current(), entries(), cursorEntry(), toggle, setOpen, setTree, setSort, collapseGroup. g.changeEntries() is the tracked entry list.
- g.graph (graphState): newGraphState(). Signals: data (graphData{commits,rows}), incoming, outgoing, loading, done, err, expanded, upstream, outdated, cursor (entry key). list *ui.ListElement set while mounted. g.graphEntries() is tracked.
- initViews must call: newCommitState(), newChangesState(g.changeEntries), newGraphState(), newLogState(g, ""), restoreState(), registerRestorers(). Part 3 owns newLogState; it must also make log state signals if views read it.

## listState[T] (liststate.go) for dialogs (part 2 and 3 copy it)
Fields are signals: open, loading, err, items, selected(int). gen is plain. newListState[T](open) / openList[T](), reopen(), begin() int, apply(gen, items, err) bool (sets err/loading before items), rows() []listRow[T]{Index,Item} (tracked), current() (T,bool), clampSelection(). Use boxedList(rows, listRowKey, list.ViewOptions{...}, item). Everything a row shows must be in T.

## Widget helpers (widgets.go) changed signatures
- button/primaryButton/smallButton(label, disabled func() bool, onClick func()) ui.Element (nil disabled ok).
- iconButton(label, svg, disabled func() bool, onClick func(), keys ...string) ui.Element (was a bool-returning call).
- dialogButtons(cancel func(), label, disabled func() bool, ok func()).
- modal(open *ui.Signal[bool], title, width token.Size, body func()).
- boxedList is generic over the items source; returns *ui.ListElement.
- secondary/paragraph/errorText take a string or a func() string.
- errorState(title, err error, retry func()): read the err signal before calling (use ui.DynamicOn).
- gate(ready func()) on Git shows a loading/no-git/no-repo/error state around ready; unavailable() reports it; unavailableState is the type.

## Key helpers (listkeys.go)
keyIs(k ui.KeyEvent, mods, key); g.commitFileKeys(k ui.KeyEvent, cm, f) bool; copyRevisionShortcut(k ui.KeyEvent, cm) bool. Old (l, ...) forms are gone: logview.go and logdetails.go must call them from OnKey handlers.

## Mechanical edits outside my files
commitflow.go, commitops.go, blame.go (clipboard Set, TODO removed), openfile.go (cursorEntry), changemenu.go (tree.Get, s.entries()) , plus the regex rewrites of g.phase/g.busy/g.settings/g.snap/g.commit reads in other gitui files. changemenu.go still has the Chosen() TODOs (part 2 or 3).

## Tests I changed
main_test, task_test, views_test (setStatusFiles helper, Point args, AccessNamed), scmfit_test (float32 width, one-arg NaturalTextWidth), scmrows_test, commands_test (cursor by key), hooks_test, graphscroll_test (TakeTurn, signal reads), persist_test (signals, Press/MoveTo/Release/ClickAt with ui.Point).
Test files of parts 2/3 with old reads (still to fix): commitflow_test, diffmodes_test, diffnav_test, editorgit_test, refcommands_test, remoteflow_test.

## Behavior notes
- Cursor in the Changes and Graph lists is the entry key, not the index.
- The commit button is rebuilt (DynamicOn) when its label or tooltip changes. The message field remounts when its placeholder changes.
- Enter in a list is handled in OnKey, not OnActivate.
- Persist still reads g.log.split, g.log.details.split, g.log.filter, g.viewed, g.diffOpts as plain fields; part 3 must keep or adapt them.
- skeleton.go todoSkeleton passes &choice to todoRowContent; part 3 must adapt todoRowContent.

## Open
- Package does not build until parts 2 and 3 finish: unit tests did not run.
- Callers in other packages of StatusItems and TitleActions need no change (they now wrap ui.Dynamic / ui.Show inside).
