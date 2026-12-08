# wave9: internal/prui (PARTLY DONE, stopped by the coordinator)

State: non-test code is migrated and `go build -gcflags=-e ./internal/prui/` is clean, gofmt is clean, no TODO(mygo 1.0) is left in non-test code. The tests are only partly migrated: `go vet` / `go test` do NOT compile yet. Nothing was run with go test.

## Files, non-test code (all fully migrated)
prs.go, state.go, stateview.go, status.go, actions.go, widgets.go (stateTag removed), queries.go, sideview.go, detail.go, detailview.go, notifications.go, dialog.go, create.go, diff.go, review.go, logs.go, agentreview.go. merge.go, pickers.go, threads.go and the api/rest files needed no change.

## Test files
- Done (compile errors gone, untested): access_test.go, state_test.go, rowfit_test.go, create_test.go.
- Regex pass done on all test files (side/current/branch/notifs/Phase()/dialog open/picker open/createForm Peek, tt.Access -> tt.AccessNamed). Helpers added to fakes_test.go: hs.side(), hs.dialogOpen(), hs.pickerOpen(), (*section).get(), d.idle() uses Peek.
- Still failing to compile (run `go test -gcflags=-e -count=1 -run XXX ./internal/prui/` to list): detail_test.go (d.busy/d.draft are signals, dialog fields choice/checks/body/busy/err are now `hs.p.dialog.Peek().X.Peek()/Set`), diff_test.go (tab.expanded is now *ui.Set: use PeekHas; d.threads), features_test.go (createForm fields are signals, picker fields are signals: `hs.p.picker.Peek().err.Peek()`, custom sections), format_test.go:221 (a bool field became a signal), notifications_test.go (notifs is a struct signal: use `.Peek().err`; `fetchedAt` write needs `hs.p.updateNotifs`), prs_test.go (`hs.p.checks[31] = x` -> `hs.p.setCheck(31, x)`; `hs.p.StateView()` has no return value now; a `now` write at line 320; the double-click test at ~355 may fail because the toggledAt guard was dropped).
- Tests to add after it compiles: `tt.Untracked()` assertions on the view tests, timer tests (side auto refresh, detail refresh, notification poll) must use `tt.Advance` as well as the fake `env.Now`. The tests do not call t.Parallel, so no ui.TakeTurn is needed.
- Not run yet: go vet, go test (also -race), `go tool mygo vet internal/prui`, TestDesignRules, e2e.

## Exported API changes (callers: internal/workspace/github.go and others, to migrate later)
- `(*PRs).StateView() bool` -> `StateView()` (no result). Use `ui.Show(w.prs.Ready, panes, w.prs.StateView)`.
- `Ready()`, `Badge()`, `NotificationsBadge()`, `NotificationsLoading()` are tracked reads: pass the method values as funcs (`w.prs.Badge`) to Count/Busy options, never call them in a view body.
- SideView, SideActions, StatusItems, NotificationsView, NotificationsActions, Overlay are mounted once and follow signals (no per-frame calls). Overlay mounts its dialogs itself.
- `FocusList` uses a stored list ref.
- `AgentReview.Status()` is a tracked read; `AgentReview.Options()` gives `Busy` as a func (`ar.loading.Get`).
- Phase, Closed are methods now (ghshared.Session): `p.Phase()`, `p.Closed()`.
- Detail/diff/log/create views take no context.

## Model decisions
- prData keeps plain fields plus one `ver` signal: writers call `d.touch()`, views read `d.track()`. Slices/maps are cloned before edit (editThreads, editTimeline, setViewedLocal) so DeepEqual memos see changes. Cards use `dataView(d, read, build)` (DeepEqual memo + ui.DynamicOn).
- PRs signals: branch, notifs, current, checks (copy-on-write via setCheck), refreshed, side (*sideState with section.open/data signals), detailSet, createForm, dialog (*dialogState), picker (*pickerState), checkoutBusy, notifSel.
- Timers replace per-frame polling: ui.Watch + c.After with cancel on cleanup (side auto refresh, detail refresh, notification poll).
- dialog stays a plain spec; openDialog builds a dialogState with signals. Overlay is two DynamicOn over p.dialog / p.picker. A Watch on `open` re-opens it while busy (old behavior). picker rows: a signal per row synced with a ui.Set; ui.For over visible().
- createForm fields are signals; the compare load is triggered by a Watch (replaces the check in the render). Thread annotations: threadView is a fixed box (Height Fill) with a dataView inside; diffTab.expanded is a *ui.Set, hideComments is a signal; Annotations func is tracked (d.track(), expanded.Keys(), hideComments.Get()).
- review.go: reviewView is a DynamicOn on {empty, server} that calls rt.view.Render once per key.

## Behavior not kept / risks
- The doubleClickWindow/toggledAt guard on section headers is gone (check the double-click test).
- Relative times are computed when a row/card is built, not every frame.
- A reload of the file list does not refresh multidiff entries (same as before: SetEntries only in openDiff).
- Thread box height comes from the annotation slot (Height Fill), as in reviewui.

## Open
- Finish the test migration above and run vet, test, -race, mygo vet, TestDesignRules.
- Write the final verification once the tests pass.
