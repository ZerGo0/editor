# Wave 13: e2e git failures

All 8 assigned tests and the 4 stress scenarios (stacked Staged Changes diff 210 and 10k files, leak check of the stacked diff, switch branch with 10k files) pass.

## Root causes and fixes
1. Changed-file rows had role treeItem, not listItem (all of: CommitsChange, OpenChanges, AltZ, WorkingTreeChangesTab, DiffLayout, RowKeys, stress "no changed file row").
   internal/design/list/view.go: for a flat Tree:true list, flatTreeItem was applied to the list row element (r.Element()), which replaced the listItem role. At 51df2d3 the inner element that Row returns carried treeItem/Level/Expanded and the list row stayed listItem. Now flatTreeItem(row, it) is applied to the element Row returns, with Label(AccessName(it)) as before. (Another agent made the same edit and it was reverted once by someone else: check that view.go still has "row := Row(" before the Tree check.)
2. TestEmptyMessageCommitsFromTheEditorTab: the toolbar Commit button was enabled before the first status snapshot loaded, so the test clicked it while g.status() was nil and startCommit returned silently. internal/gitui/scmmenu.go: the title Commit button is disabled while busy or while the status is nil (same as the commit button in the form, commitEnabled).
3. TestConflictsEnterOpensTheMergeEditorWithFocus: workspace/view.go refocuses main when no tab is open and c.Root().FocusWithin() is false and no surface is open. A focus inside a layer (the dialog) is not inside Root, so the focus was taken back at once. internal/gitui/overlay.go: new Git.DialogOpen() (tracked: any git dialog or popup open). internal/workspace/prompt.go: surfaceOpen also reads gitDialogOpen(). Other overlays (prui, issueui, peek) have the same pattern and are not covered.
4. TestAltZWrapsTheStackedDiff: two problems.
   - internal/multidiff/render.go: bodyKey now has a wrap field, read by a probe Configure on a scratch DiffState (tracked reads: w.config), so the diff remounts when wrapping changes (MyGo beta.6 does not re-wrap a mounted FitContent diff).
   - internal/workspace/wordwrap.go: the per-tab override was found only through w.mountTab, which is set only while a tab view is built. Diffs of a stacked diff mount lazily, so the override was ignored. New diffTab(): mountTab, else the active tab when it is virtual. In a split with a lazy mount in a non-active group the active tab's override would apply (known limit).
5. TestSourceControlRowKeysAndStackedDiffFocus (test change, intent kept): the sticky (pinned) file header is last in tree order in MyGo 1.0, so the first "Open File" button was b.txt's. e2e/gitkeys_test.go: new openFileOf(app, win, name) picks the Open File button inside the header of the named file by bounds.
6. Stress scenario "switch branch with 10k changed files": the Git overlay (branches popup, dialogs) was never mounted. app.openProject made the window, then ws.Attach(win) created w.git; the view ran once and read w.git == nil in overlays() (and gitSideView, title actions). This is a race that shows with FrameStats env. internal/workspace/workspace.go: new AttachServices() (attachGit + attachGitHub, no window needed; the update queue holds posts until the window exists), removed from Attach; internal/app/app.go calls ws.AttachServices() before a.newWindow(o).

## Files changed
internal/design/list/view.go, internal/gitui/scmmenu.go, internal/gitui/overlay.go, internal/multidiff/render.go, internal/workspace/prompt.go, internal/workspace/wordwrap.go, internal/workspace/workspace.go, internal/app/app.go, e2e/gitkeys_test.go.

## Checks
go vet -gcflags=-e (gitui, multidiff, design/list, workspace, app), go vet -tags e2e ./e2e, go tool mygo vet ., go test of those packages and internal/design (TestDesignRules, TestNoMotion), gofmt: clean/pass.

## Open
- Other code that reads w.git, w.prs, w.issues at view time is now safe for git and github (all attached before the window). Other widgets that call ui.Show on state set after Attach are not checked.
- Lazy diff mounts in other places (history, prui review, single diff tabs) call ConfigureDiff outside mountTab: the diffTab() fallback covers virtual tabs only.
- Tree has two nodes per flat Tree row (listItem outer, treeItem inner with the row label), as at 51df2d3.
