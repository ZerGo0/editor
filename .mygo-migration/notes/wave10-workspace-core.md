# Wave 10: internal/workspace core (part 1) - NOT STARTED (stopped before any edit)

Status: I read the playbook, all notes, and these files: workspace.go view.go host.go documents.go editorgroup.go editorstate.go tabs.go tabbar.go
guard.go update.go env.go viewstate.go wordwrap.go sidebar.go activitybar.go, plus internal/layout (group.go, node.go).
I made NO edits. Every file in scope is still in the state the migrate-ui tool left it (with TODO(mygo 1.0) comments). No file is migrated.
Not read yet: toolwindows.go resize.go maximize.go status.go notify.go titlebar.go chrome.go watermark.go keys.go codekeys.go actions.go focus.go
surfacefocus.go config.go editorconfig.go fontfamily.go prefsstate.go findstate.go nav.go breadcrumbs.go editormouse.go tabmove.go editordrop.go, and the tests.

## Findings that shape the design
- The app calls ws.View() (guard.go) with no context; app/actions.go already wraps it. ApplyTheme(settings) is also called by app/welcome.go (it must become a func() design.Settings reading signals, see wave6-design-root).
- internal/layout (Group, Tab, Node) is plain structs and is outside my scope. Views cannot follow it, so the model needs a revision signal.
- Layout mutators outside my files: virtual.go (g.Close, layout.Remove), hotexit.go (g.Open, g.Active), search.go (layout.Split), filecommands.go (Preview = false). They must call the same "layout changed" method.
- The old view() ran ~20 per-frame hooks: syncEdited, syncTitle, updateProblems, syncGoToLine, nextDiffFrame, shortcuts, trackNavigation, endViewerFrame, gitFrame, autoSave, publishViewState, syncBackups, syncOutsideWatches, holdFocus, releaseFocus, endKeyFrame, publishStateChange, runPendingUpdates, frames.BuildStarted. Each needs a decision: a ui.Watch on model signals, a call from the handler/update that changes the state, or removal. Several belong to parts 2/3 (gitFrame, syncBackups, syncOutsideWatches, autoSave).
- wordwrap.go reads w.drawingTab / diffPath / lastDiffPath, which are per-frame globals. They have no meaning in a run-once view: wrapping must be a function of (tab path, diff?) read inside a binding or DynamicOn key.
- Word wrap needs a test: setting editor.State.SoftWrap then Refresh may not re-wrap a mounted editor (followups.md). If not, key ui.DynamicOn on the wrap state so the editor remounts.

## Planned model API (not implemented)
- w.rev *ui.Signal[int] bumped by w.layoutChanged(): tabs opened/closed/moved/pinned/previewed, active group or tab, group split/remove, doc modified/deleted/loading state. Views read w.rev.Get() first.
- Window structure: ui.DynamicOn keyed on a structural signature of the layout tree (group IDs, nesting, vertical flags, maxGroup), so a sash resize does not remount.
- Per group: tab strip (chrome.TabStrip with a tabs func reading rev, selected signal kept equal to g.Active) and a content area ui.DynamicOn keyed on the active tab (replaces c.Key(tab.ID)).
- Sashes: one *ui.Signal[float32] per layout.Node, written back to Node.Percent by a Watch; layout.Even / Expand must re-sync the signals. sidebarWidth, sidebarHidden, panel sizes, tools.openEditors/explorerCollapsed become signals; githubPanes/explorerPanes use pane.NewStackState().
- Settings changes: SettingsChanged must call w.settingsView.Refresh() and w.keysView.Refresh(); constructors prefs.NewSettingsView / NewKeysView; palette.New(); findwidget.NewShared().
- Window view: design.Root(themeSettings, content); the model keeps all state; telemetry FrameClock.FrameStarted from ui.OnFrame; Input via ObserveInput.
- Handle/Bind(&tab.Handle) -> keep a ui.Element per tab with .Ref and call el.Focus() from handlers; largefile.State.Focus(); viewer State/Preview Focus() and FocusWithin().

## Open problems
- Whole task remains. Next agent should start with the model (workspace.go, a new small file for the layout revision), then view.go/guard.go, editorgroup.go/tabbar.go, sidebar/toolwindows/resize, then status/titlebar/notify/keys/focus, then config/wordwrap.
- go vet ./internal/workspace cannot type-check until gitui and prui compile (check go vet ./internal/gitui/ ./internal/prui/).
