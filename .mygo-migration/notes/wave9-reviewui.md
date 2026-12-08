# wave9: internal/reviewui

Done: internal/reviewui. go vet -gcflags=-e, go test (count 3, 8 tests, 2 new), gofmt, go tool mygo vet, TestDesignRules: clean. No TODO(mygo 1.0) left. golangci-lint reports 2 old staticcheck findings (QF1001 in notes.go rows, ST1005 on errNoSource); not touched.

## Exported API changes
- None in signatures: New, Tab methods (Title, Close, Done, Composing, Decide, ApproveWithNotes, Dismiss, Abandon, AddGlobalComment, View), Deps, Source, Changes, PullRequest, Decorate, the command IDs are the same.
- Done() and Composing() now read signals, so a binding calling them follows the tab.
- Tab.View() runs once per mount (workspace virtualTab calls it as before). Tab state lives in signals on the Tab, so a remount keeps it.
- Source.Status() is read inside a ui.DynamicOn key (with View().Entries() and the mode). It follows the source only if Status reads signals. Callers gitui/review.go (ReviewChanges.Status reads g.phase, t.loaded, t.loading, t.err) and prui/agentreview.go (AgentReview.Status) must make those signals, and must set loaded after SetEntries. Same for Changes.Base() and PullRequest.PR() (the toolbar subject reads them inside a text binding; the PR title and branch base show new values only when the mode signal or another signal it reads changes).
- Entry.* uses the multidiff 1.0 shape: SelectionActions(d, s, done), Actions(), Annotations followed by WatchFunc.

## Patterns
- Draft composer: composerState{draft *Signal[draft], text, suggestion *Signal[string]}; text areas bind the signals; structure changes use ui.Show / ui.DynamicOn on small bool keys so typing does not remake the field.
- Lists of cards: ui.For over a ui.NewMemoFunc(..., slices.Equal) with note as item (note is comparable, so an edited note remakes its card).
- Annotation row height: body.Size() watched with ui.Watch; heights stay in a map and a measured counter signal re-runs the annotations WatchFunc.
- Modal with changing text: ui.DynamicOn(t.confirm.Get, ...) builds dialog.Modal(t.dialog, ...) per kind; a Watch on t.dialog resets confirm (and the diff pick) when it closes.
- Diff type switch: ui.Watch on (pick, mode, dialog) calls switchMode or asks to confirm; content remounts through the mode in the DynamicOn key.
- Test rig: Post uses r.c.Post (r.c = ui.Current() in the view), until() spins frames with a deadline, ui.TakeTurn(t) in each test, Untracked() checked in Cleanup. Pointer tests use Tester.Find, Press(p, 0), MoveTo, Release(p).

## Behavior not kept
- None found. The selection comment bar now shows on pointer release (multidiff behavior).
- Switching away from a mode with annotations: the Select keeps the new pick while the dialog is open; cancel or Escape resets it (as before).

## Open
- Sources must expose Status/Base/PR through signals (see above), else loading to loaded, errors and the PR title show only after another signal changes (the old code rebuilt every frame).
- Editing an annotation text: wrap and other live settings follow the multidiff open item.
