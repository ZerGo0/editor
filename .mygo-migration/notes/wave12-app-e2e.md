# Wave 12: internal/app, root main package, e2e (Go code)

Files changed: internal/app/{welcome.go, welcome_test.go, actions.go, app.go, config.go, unopened.go}, e2e/qa_measure_test.go.
Untouched (no 1.0 change needed): the other internal/app files, main.go, e2e_on.go, e2e_off.go, profile*.go, all other e2e files.
Checked with `gopls check` (it type-checks while internal/workspace does not build); see the end for the go vet / go test result.

## Changes
- welcome.go: the welcome window follows the workspace pattern. `welcomeView` runs once: `ui.Watch(home.config)` sets the zoom, then
  `design.Root(a.welcomeThemeSettings, a.welcomeContent)` (settings = `workspace.ThemeSettings(a.settings)`, re-read when `home.config` changes).
  `ui.ListState` is gone: `list.View(home.recent, key, ViewOptions{Select: home.chosen}, recentItem).OnActivate(open).OnKey(recentKey)`.
  Files dropped on the window: `c.Root().OnFileDrop`. Buttons use `.OnClick`. Notice: `ui.DynamicOn(home.notice.Get, ...)`. Links row: `ui.Show(home.linked.Get, ...)`.
- `welcomeState` is made by `newWelcomeState()` (in `New`): signals `recent []recentProject{Root, Missing}`, `chosen string` (the selected root, was `row int`),
  `notice *unopened`, `linked bool` (a project window exists: shows Settings / Keyboard Shortcuts), `config int` (settings revision).
  Write them only through `a.updateHome(fn)` (it runs fn in `welcome.Update` when the window exists, else directly).
- `checkRecent()` rebuilds `recent`/`linked` (stat of each root) and keeps the selection (or the same index, clamped, when the chosen root is gone).
  `removeRecent` now calls it. `settingsChanged` bumps `home.config` (theme and zoom of the welcome window follow settings).
  `showUnopened` sets `home.notice` through `updateHome`. The `win.Update(func(){})` repaint calls are gone.
- actions.go: `App.drawing` (set for the duration of the view build) cannot work with a run-once view. `App.views map[*ui.Context]*workspace.Workspace` is filled in
  `projectView` (removed with `ui.OnCleanup`); `commandSource.Lookup/Run` find the workspace with `ui.Current()` (recover when called outside a window), so
  disabled state in bindings and the window passed to `commands.Run` belong to the window that asks.
- config.go: `diffmode.Session.Whitespace/ShowMoves` are signals: `.Set(...)`.
- e2e/qa_measure_test.go: no tester and no `design.Apply`: `ui.ShapeText(text, style.FontSize(size), 0).Width` (mutex kept).

## API other files must follow
- None exported. Package-internal: `App.drawing` removed (`App.views`, `viewWorkspace()`), `welcomeState` fields changed, `App.updateHome`, `App.welcomeView` still exists with no argument.

## Behavior differences
- Key hints on the welcome buttons are read when the window is made (a keymap change shows after the window is made again).
- Removing a recent project by its x button keeps the chosen root when it is another row (0.10 kept the row index).
- Settings change while the welcome window is open: theme and zoom follow; the key labels do not.

## Results
`go vet -gcflags=-e ./internal/app/ .` and `go vet -tags e2e ./e2e/` clean; `go test ./internal/app/ .` pass (welcome test also asserts no untracked reads);
`go test ./internal/design -run 'TestDesignRules|TestNoMotion'` pass; `go tool mygo vet ./internal/app` clean; gofmt clean; no TODO(mygo 1.0) in scope.
The e2e suite was not run (the main agent runs it). Check in the e2e run: welcome window (open-folder / open-file / new-file / remove buttons, list keys), and that
command buttons in each project window are disabled/enabled for their own workspace (`App.views` lookup).
