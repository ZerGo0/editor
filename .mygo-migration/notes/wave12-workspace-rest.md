# Wave 12: internal/workspace rest - DONE

Scope: git github review compare viewers virtual peek definition referencesearch problemnav insights search quickopen gotoline switcher openrecent history
unicodemarks brackets commitmessage fileops filecommands filedelete explorermenu explorercmds fileundo fileformat untitled unsaved saveconflict confirm prompt
outside watch ignored foldersettings confignotice hotexit, and all internal/workspace/*_test.go.
State: `go build ./...`, `go vet -gcflags=-e ./internal/workspace/... ./internal/design/... ./internal/search/...` and gofmt are clean. No TODO(mygo 1.0) is left.
`go test ./internal/workspace/...` passes, also with -race. The workspace package takes about 2.3 s.

## Model API added or changed
- `prompt` (prompt.go) is a struct: `open`, `spec`, `value`, `err` signals, `failed`, `submit`. `w.ask(title, action, value, submit)` opens it. `w.promptView()` is mounted once in `window()`.
  `w.surfaceOpen()` is true while the palette, a search dialog, the prompt or the notification center is open. The "no editor" refocus Watch in view.go must not run then.
- Compare tabs: `compareTab.caret` signal; the view is a DynamicOn on `w.Buffer(path) == ct.live`. `compareBody` sets `w.mountTab` while it configures the diff, so Alt+Z overrides follow the virtual tab.
- peek.go: `peekState.anchor` signal. `peekView()` runs an OnFrame loop (`trackPeek`) only while the peek is visible. `symbolnav.Env.WindowKeys` is new (see core edits).
- viewers.go: `viewerContent` ends with `v.View()` and `w.focusContent`. The `shown`/`drawn` maps and `endViewerFrame` are gone.
- github.go: `githubView` is a Show of `w.prs.StateView` or `w.githubStack`. `syncGitHubCollapsed` seeds `w.githubPanes` and runs in `snapshotTools`.
- fileformat.go: `indentsChanged(tab)`; line ending and language changes call `layoutChanged()` and `w.focusTab.Set`.
- guard.go: the window content is wrapped in `ui.Errored(w.viewFailed, ...)`. `viewFailed` logs the panic, calls `viewPanicked` (error notice once, `OnPanicLoop` after 6 builds) and shows a "Try Again" placeholder
  that calls `reset`. `w.panicShown` and a posted reset of `failedBuilds` end the loop count after a clean rebuild. `View()` still recovers a panic of the first run.
  `placeholderAction(title, message, label, run)` is new in editorgroup.go.

## Core and shared files edited (small, additive)
- update.go: `update()` no longer recurses through the reassigned `fn` (`run := fn`); `windowContext()` returns the context or nil outside a window.
- keys.go: `whenContext` uses `windowContext()` (tests call editor input outside a handler).
- view.go: the no-editor refocus Watch also checks `!w.surfaceOpen()`; `main()` and window content use `ui.Errored`.
- toolwindows.go: `snapshotTools` calls `syncGitHubCollapsed()`. workspace.go: `prompt: newPrompt()`, field `panicShown`.
- revision.go: `activityState.config`; a setting change re-runs `afterChange` (decorateCode, scanSymbols, ...).
- editorgroup.go: `focusContent` clears `w.focusedTab` on cleanup (a closed tab no longer stays "focused"); `placeholderAction`.
- prompt.go: `surfaceOpen` includes `w.noteCenter.Get()`.
- internal/workspace/symbolnav/peek.go: `Env.WindowKeys focus.Keys`; the peek panel uses `Watch(panel)` and `Run()`, so F4/F12 and other window keys work with the focus inside the peek overlay.
  workspace/peek.go passes `w.modalKeys()`.
- internal/design/chrome/commandcenter.go: the command center button has `KeepFocus()`, so opening Search Everywhere from it returns the focus to the previous part.
- internal/design/picker/dialog.go: the panel max height falls back to `s.Fill` while the window size is still 0 (first frame). Before, a picker dialog without layout (Recent Files) was 10 px high in its first frame.

## Behavior that differs from 51df2d3
- Escape in the notification center first dismisses the tooltip of the focused icon button, then closes the popover (two presses when the button has keyboard focus).
- The Recent Files and other picker rows are reported by the tester as `RoleListItem` (an option row is a list item); the focused row is the active descendant of the query field.
- Standalone diff testers need `w.registerModalShortcuts()`, `Root().ObserveInput(w.observeInput)` and a virtual active tab for Alt+Z (see wordwrap_test.go). The app uses the real window.
- Settings changes reach open editors and diffs only through `w.SettingsChanged()` or `w.configChanged()` (tests that call `Settings.Set` call it too).

## Test migration notes
- Action.SetCommands is read once when a status item or the command center is built: tests install the stub before the Tester (gotoline_test.go, transient_test.go).
- Double clicks use `tt.ClickCount(p, 2)`. Menus drawn in the window are read as `ui.RoleMenuItem` access nodes (titlebar_test.go).
- Peek rows are sorted by their bounds (the access order of tree items puts a parent after its children).
- Parallel tests that make a workspace call `ui.TakeTurn(t)` after `t.Parallel()`. A parent test with parallel subtests must not take the turn itself (deadlock).
- decorateCode runs from `afterChange`; standalone testers use `decorateEachFrame` (features_test.go).

## Open problems
- Not run: `task check`, `task test:e2e`, whole-repo `go test ./...` (forbidden for this wave).
- IconButton-like controls that take focus on click (design/action) may need `KeepFocus` where the old buttons did not take focus; only the command center was needed by tests.
- internal/workspace/filetree/view.go: a temporary debug edit was reverted with `git checkout` by mistake; the file equals HEAD (2f343ec) and has no other change.
