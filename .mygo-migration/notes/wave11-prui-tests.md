# wave11: internal/prui tests (DONE)

State: `go vet -gcflags=-e ./internal/prui/` clean, `go test ./internal/prui/` and `-race` pass, `go tool mygo vet internal/prui` clean, `go test ./internal/design` (TestDesignRules) passes, gofmt clean, no TODO(mygo 1.0) in internal/prui.

## Non-test fix (real regression against 51df2d3)
- sideview.go sideSearch: the Watch on side.field cleared the search on its first run (field "" while a search exists, e.g. after runSearch from code). Now it clears only when the field changes to "" (prev != ""), as the old Changed() check did.
- sideview.go: the doubleClickWindow guard is back (500 ms, sideState.toggledAt, PRs.clickHeader). Reason: a header row remounts when its open state changes (open is part of the row value), so the second click of a double click hits a new element and design/list sees Clicks == 1, so OnClick toggled twice. Enter still toggles without the guard (activate). Same remount effect may hit other design/list users that toggle on OnClick (file trees): see open problems.

## Test patterns (copy in other packages)
- Model fields that became signals: `d.busy.Peek()`, `d.draft.Set(x)`; dialog/picker: `hs.p.dialog.Peek().body.Set(x)`, `.spec.title`, `.checks[0].Set(true)`; picker selection is a ui.Set: `hs.p.picker.Peek().selected.Set("bug", true)`.
- Plain prData fields changed by a test need `d.touch()` so views and watches see them.
- Plain struct signals (notifs, current, branch, section data): change them with the production helpers (`p.updateNotifs`, `p.updateCurrent`, `sec.update`, or Peek, edit a copy, Set).
- Timers (c.After in side auto refresh, detail refresh, notification poll) fire with `tt.Advance(d)`; also move the fake `env.Now`. Set the due-time input (`p.refreshed.Set`, `d.touch()` after `d.loadedAt`, `updateNotifs` fetchedAt) BEFORE building the Tester.
- Popover menus (action.MenuIconButton) are not system menus: use `chooseMenuItem` in features_test.go (AccessByRole RoleMenuItem + ClickAt). `tt.ChooseMenuItem` still works for context menus opened by RightClick.
- A pointer to a signal compared with nil always compiles (`tab.err != nil`): use `.Peek() != nil`.
- View tests assert `mustBeTracked(t, tt)` (tt.Untracked() empty): detail overview, notifications, create form, diff tab, side list. Added in fakes_test.go.
- A request of the old StateView test: `ui.Show(p.Ready, panes, p.StateView)`.
- fakeBackend.lastArg() reads arg under the lock (a -race failure in the checks test).

## Open
- design/list `clicks`: a double click on an Item that has OnClick but no OnDoubleClick calls OnClick on the second click when the row remounted between the clicks. The old toolkit ran OnClick for the first click only. Consider ignoring clicks with count > 1 when OnDoubleClick is nil, or keep the open state out of the row value.
- Tests do not call t.Parallel, so no ui.TakeTurn.
