# Untracked read in Git.ready (gitui.go:199)

Status: diagnosed, no code changed, no temporary test files created.

Likely caller: Workspace.ViewState (internal/workspace/viewstate.go:23) calls w.git.Ready(), which calls Git.ready() and reads g.phase.Get(). ViewState runs from publishViewState (revision.go:93, in an update) and from app/menu.go:112 (App.viewState), never inside a binding. It is a one-time snapshot, so a Peek read is the intended fix.

Next step: make Git.Ready() use g.phase.Peek() (Ready is only used by ViewState; prui has its own Ready). Then mount workspace.View and gitui views with ui.NewTester (see workspace/git_test.go, gitui/views_test.go newTester) in a temporary test, print tt.Untracked(), fix other reads the same way, delete the test.
