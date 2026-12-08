# wave11: gitui diffs (diff tabs, patch tabs, blame, conflicts, rebase, merge)

Done: diffview diffload diffnav diffscroll diffoptions hunkactions hunkpatch gutter linechange blame blamestatus editortitle editorcommands selectedranges compare revisionfile openfile patchtab grouptab review conflicts merge mergemodel rebase rebasemodel savefiles discard, and tests diffview diffscroll diffnav diffmodes editorgit. No TODO(mygo 1.0) left in internal/gitui. gofmt, go build, go vet and go tool mygo vet on internal/gitui are clean; go test ./internal/design (TestDesignRules) passes. go test ./internal/gitui passes except TestLogColumnsResizeFromTheHeader (log group, persist_test.go:297).

## Package API changes other files must follow
- diffTab: layout, loading, err are signals (*ui.Signal[int|bool|error]); state, engine, media, live, focused stay plain mirrors. New: shown, caret signals.
- patchTab: title, items, loaded, loading, err are signals. Build one with newPatchTab(g, id, title, view). Tests that build `&patchTab{...}` by hand must use it.
- ReviewChanges: Status/Title/Base read signals. Status sets loaded after SetEntries, as reviewui expects.
- mergeTool: loading, err, current are signals; newMergeTool(g, rel, id); mergeSplit/rowSplit signals follow g.layout.MergeSplit/ResultSplit (written back on change, not on mount).
- changeState{open, index, rev signals}, conflictsState (listState[git.ConflictFile]), rebaseState (listState[git.TodoItem] with per-OID choice and message signals): all built in place by Git.initDiffViews (diffoptions.go), never reassigned.
- diffOptions gets a version signal: call o.changed() after a change of inline, expandAll or hideNumbers. Mounted diffs follow it (followDiffOptions); Wrap changes through toggleWrap + changed().
- Git.baseRev and caretBlame.rev signals: Base() and the caret blame read them, so a loaded base or blame refreshes whoever reads Base() in a tracked scope (blame status, quick diff). workspace.applyDiffBase reads Base() per tab: it must run in a Watch or Dynamic to follow.
- conflictItem(f) lost its merge parameter (list OnActivate does the merge); iconButton/button signatures are the widgets.go ones (disabled func, onClick).
- multidiff Entry.Frame -> Entry.Mount (patchtab fileEntry).
- noteTree was removed from persist.go: Git.followTree (diffoptions.go) replaces it.

## Core files edited (additive)
- gitui.go: field baseRev; initViews calls g.initDiffViews() before restoreState.
- skeleton.go: todoSkeleton uses a signal for the action; mergeTool.skeleton uses newMergeTool.
- persist.go: removed noteTree.
- persist_test.go, stack_test.go: tab signals; tt.Close() before simulating a restart (a mounted tab saved the whitespace choice when the test reset the session); ClickCount for the double click on the merge divider; the stack test clicks the topmost Stage Changes button (the pinned header is last in tree order).

## Patterns
- Tabs keep plain mirrors (state, engine, media) next to signals that carry changes; views switch with ui.DynamicOn on small comparable keys (error text, loaded, empty; diffBodyKey for diffs: texts, layout, wrap).
- Persisted layout: ui.Watch writes back on change (followDiffChoice, followTree, followSplit); the diff split percent is copied by syncSplit from DiffState.OnView, on unmount and on close.
- Dialogs (conflicts, rebase, change popup) mount once from Overlay and follow signals; the rebase title remounts on the onto signal; per-row action select uses one signal per OID.
- Blame: a memo (caretBlameShown) feeds a Watch that sets the inlay and a DynamicOn that builds the status item.
- Merge: arrows are absolute buttons with s.Dynamic reading a scroll tick signal; an OnFrame loop polls the pane scroll and stops after scrollIdleFrames idle frames, restarted by input on the pane rows and by move().
- Old-side scrollbar overlay of the split diff kept (diffscroll.go); tab.bar.bar and tab.localBar() kept for tests.

## Behavior not kept
- Blame decoration and status text recompute when their signals change, not every frame: the "x days ago" text updates on the next caret or buffer change.
- Rebase: a reword row whose editor was never shown has no message (as before); the message field refills with the subject only when it is empty at mount.
- Merge arrow position follows scroll through the polling loop, not each frame.
- Conflict list: Enter and double click both use OnActivate.

## Open
- Whole-window behavior (E2E) not run in this wave.
- workspace must call BlameStatusItem once (it builds its own Dynamic) and read Base() inside a tracked scope.
- Mounted diff does not re-wrap on Wrap + Refresh in beta.6: wraps(path) is in the diffBodyKey, so the diff remounts; a settings change of wrap outside gitui needs the diffOpts.version bump (g.diffOpts.changed()).
