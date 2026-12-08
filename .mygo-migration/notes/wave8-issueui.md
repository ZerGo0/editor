# Wave 8: internal/issueui

Package done: internal/issueui. `go vet -gcflags=-e` clean, `go test` passes (also -race -count=3), gofmt clean, `go tool mygo vet` clean, no `TODO(mygo 1.0)`.
`TestDesignRules` reports no issueui finding (it fails today only on internal/viewer/image.go:324-325, not in this scope).

## Exported API changes
- No exported signature changed beyond what the tool did (`SideView()`, `SideActions()`, `StatusItems()` lost `c`).
- `Issues.Phase`/`PhaseErr`/`Closed` are now methods (from ghshared.Session); nothing outside issueui used the fields.
- `Badge()`, `CommitTemplate()`, `Completions()` read signals with Get: they are tracked. Workspace (internal/workspace/github.go):
  - line 127: `Count: w.issues.Badge()` -> `Count: w.issues.Badge` (pane.Pane.Count is `func() int`); the badge then follows loads and settings.
  - line 107: call `w.issues.StatusItems()` once in the status bar view; it shows/hides itself (DynamicOn on the working issue, phase, closed).
  - `SideView`/`SideActions` are views that follow the phase, settings and closed state themselves: mount them once.
  - `SetCommitTemplate(w.issues.CommitTemplate)` unchanged; reading it in a binding follows the working issue.

## Model (unexported, for reference)
- `Issues.side *ui.Signal[*sideState]` (replaced by SetSettings/apply), `create *ui.Signal[*createForm]`, `meta *ui.Signal[metaState]`, `work *ui.Signal[workState]` (all write through Peek + Set; `updateWork` also saves), `working.busy *ui.Signal[string]`. All made in `NewWith`.
- `section`: `open *ui.Signal[bool]` + `data *ui.Signal[sectionData]` (items, page, more, total, loading, loaded, stale, err written together in one Set, so a Pump write never shows a half state). `gen` stays plain.
- `issueData`: `st *ui.Signal[detailState]` (issue, comments, loaded, loading, stale, err, partErr) plus signals busy, draft, editing, editTitle, editBody, editErr.
- `apply` sets plain fields, work, side, details, meta, busy, and calls `SetPhase` last (wave7 ordering rule).

## Patterns
- Per-frame "ensure loaded" -> `ui.Watch(side.needsLoad, ...)` in the mounted list; `ensureLoaded` reads with Untrack. Same for detail "stale -> reload".
- Side list: `list.View(func() []sideRow {...}, sideRow.key, ViewOptions{Tree: true, Select: side.selected})`; `sideRow` carries everything a row shows (issue by value, header open and count) so rows remake when it changes. Enter and Left/Right go in the list's `OnKey` (selected row found by key).
- Detail page: DynamicOn on a phase key (closed/failed/loading/shown); header DynamicOn on {title, number, editing} (detail.Header reads Title once); small DynamicOns for labels that change (Close/Reopen, working button, busy spinner); cards over a DeepEqual memo of the issue (`ui.Dynamic`) and a `slices.Equal` memo of comments.

## Behavior changed
- Relative times ("3h ago" in rows, "opened this 2d ago", comment times) are computed when the row/part is made (load, refresh, edit), not every frame (as wave7-history).
- `createForm.err` is a plain string that nothing ever sets to a non-empty value (dead at HEAD too); kept as is, read once.

## Tests
- Test updates follow the new fields (`.Peek()` reads, `.Set` writes), `tt.Access` -> `tt.AccessNamed`, `ghtest.NaturalWidth` -> `testutil.NaturalTextWidth`.
- TestStartWorkingUsesSelectedIssue now puts the issue in section 0 and selects its row key (rows are derived, not stored).
- New: TestSideKeysToggleSectionsAndOpenIssues (Right/Left/Enter on the side list); TestSideViewAccessibility and TestDetailAccessibility assert `tt.Untracked()` is empty.

## Open
- None in scope.
