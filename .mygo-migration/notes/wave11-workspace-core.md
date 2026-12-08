# Wave 11: internal/workspace core (part 1) - DONE

Scope: workspace.go view.go host.go documents.go editorgroup.go editorstate.go tabs.go tabbar.go tabmove.go editordrop.go viewstate.go wordwrap.go
sidebar.go activitybar.go toolwindows.go resize.go maximize.go status.go notify.go titlebar.go chrome.go watermark.go keys.go codekeys.go actions.go
focus.go config.go editorconfig.go fontfamily.go prefsstate.go findstate.go nav.go breadcrumbs.go editormouse.go update.go guard.go env.go, plus new
revision.go. surfacefocus.go is deleted (focus returns to the opener natively). All files in scope type-check with gopls and `go build -gcflags=-e`
(the build still fails in files of the two later agents only). gofmt is clean. No TODO(mygo 1.0) is left in scope. TestDesignRules passes.
Tests of my files were migrated and type-check; they were NOT run because the package does not build yet (other agents' files).

## Model API (what other workspace files must use)
- Layout revision: `w.rev` signal, `w.layoutChanged()`. Call it after ANY change of layout/tab/doc state outside `w.update`/`w.run`
  (update and run bump it by themselves). Callers outside my files that mutate layout: virtual.go (g.Close, layout.Remove), hotexit.go (g.Open, g.Active),
  search.go (layout.Split), filecommands.go (t.Preview = false), fileformat.go, fileops.go, gotoline.go, peek.go, viewers.go, commitmessage.go.
  Layout nodes mutate in place, so views key on a structural string (`w.structure()`), not on node pointers.
- `w.config` signal, `w.configChanged()`: bump it after any setting, keymap, symbol-provider, wrap or theme change. A Watch (`watchReconfigure`) calls
  `configure` + `Refresh` on every editor. `w.wrapping()` reads it, so gitui diffs follow wrap changes. `SettingsChanged` already bumps it.
- `w.activity` memo (rev, palette query, active editor versions). `afterChange` (revision.go) runs on it: ensureActiveTabs, keepEdited,
  applyDiffBase, decorateCode, scanSymbols, bindDefinition, syncEdited, syncTitle, updateProblems, syncGoToLine, trackNavigation, autoSave(focusedTab),
  publishViewState, syncBackups, syncOutsideWatches, gitFrame. A second Watch (`diffBases`) re-runs `applyDiffBase` when `w.git.Base(path)` changes
  (tracked read of the gitui `baseRev` signal). Files that had a per-frame hook must now bump rev (or the hook is called from afterChange).
- Signals (use Get in views, Peek in handlers, Set/Update to write): `w.sidebarHidden`, `w.sidebarWidth`, `w.focusTab` (`*ui.Signal[*layout.Tab]`:
  write `w.focusTab.Set(tab)`, never assign), `w.noteCenter`, `w.noteRev`, `w.statusHidden` (copy-on-write map), `w.keys.pending` (chord),
  `w.crumbs.focus/menu`, `w.focus.sideIn/want`, `w.toasts.focus/doNotDisturb`, `w.tools.side/panel/panelHidden/panelPercent/panelMax/panelRight/sidePercent/
  hiddenViews/openSel`. `w.panelOpen()` is a METHOD (reads `!panelHidden`). `w.tools.collapsed` is only a snapshot leftover; explorer pane
  collapse lives in `w.explorerPanes.Collapsed` (use `w.setCollapsed(&w.explorerPanes, id, bool)`; `foldersPane`, `openEditorsPane`).
  `w.githubPanes` is the same kind of `pane.StackState`.
- Plain fields that stay plain: `w.active` (use `w.setActive(g)`), `w.focus.side/panel` (bool, set by `trackFocus`), `w.focusedTab`, `w.maxGroup`.
- Status bar: `w.statusLeft` funcs run ONCE at mount and must build their own `ui.DynamicOn`. `w.gitBlameStatus()` is called once there.
- Notices: `w.noteChanged()` after any change of `w.notes`; `w.closeNotice(id)` replaces `w.notes.Close(id)`; `w.notify`, `progress`, `busyNotice` unchanged.
- Editor elements: `w.editorElement(tab) (ui.Element, bool)` replaces `c.Resolve(t.Handle)` (peek.go). `layout.Tab` has no Handle.
- `w.focusContent(g, tab, focus func(), within func() bool)` (viewers.go): `focus` gives the content the keyboard, `within` is a tracked
  `FocusWithin` reader. It watches `w.focusTab`, sets the active group on focus gain.
- `w.iconButton(icon, label, command string, active func() bool, fn func())`; `w.commandItem(m, label, command)` uses `.OnClick`. Key labels are fixed at mount.
- `ThemeSettings(st *settings.Store) design.Settings` replaces `ApplyTheme` (app/welcome.go must use it with design.Root).
- Keys: `w.shortcuts`, `keyScope`, `endKeyFrame`, `surfacefocus` are gone. Main-window keys use `OnKey` on the main column (`w.mainKey`);
  modal keys (palette, finder, prompt) use `w.modalKeys()` (a `focus.Keys`) which registers `ui.Shortcut` per bound stroke and fires by-code strokes from the
  observer. `w.observeInput` (switcher.go) is also called for modal events. `w.editorInput` and `w.editorPointer` take `editor.InputEvent`.
- `w.editorFont()` returns `editor.Font` (unicodemarks.go must use it, not ui.Font).
- Tabs: `openIn/activate/removeTabs/addGroup/detachTab/MoveEditorInGroup` already call `layoutChanged`. `ToggleWordWrap` bumps config and rev.

## Behavior that differs from 51df2d3
- Alt+char strokes (typesWithAlt) run when the text event arrives (or at key up / next key down) so a non-US layout can still type; US layout swallows the text as before.
- Modal shortcuts skip editor commands and menu strokes at registration; a binding whose `when` does not match still takes the key in a modal (ui.Shortcut cannot pass it on).
- Scroll input no longer marks the session state as touched (no scroll input kind in ui.InputEvent); key, text and pointer-up still do.
- Key hints, tooltips and activity-bar labels read the keymap at mount: a keymap change shows after the next remount.
- Popovers (notification center) and modal layers do not bubble keys to the main column.
- Diff tabs follow `wrapOverrides[mountTab]` only while mounted by editorgroup.content (mountTab); a gitui remount of its own later sees no tab override.

## Open problems
- Cmd+F refocusing the find query cannot be done in beta.6 (followups.md); the find widget keeps the focus it has.
- `ui.Current()` inside Watch applies (feedback.Toast, c.CloseToast in watchNotices) is untested until the package builds.
- Tests of my files were not run. The Tester API changed: ClickAt/Press/Release take ui.Point, MoveTo, HoldModifiers + Click for modifier clicks, KeyPress + Type + KeyRelease
  for typed keys, Wheel(point, dx, dy, precise, mods), DropFiles(point, paths...).
- editorgroup `areaDrop(g)` ignores its parameter.
- Open: design.Root, FrameClock.FrameStarted, prefs Refresh, live settings to open editors, Alt+Z remount, revision signal for internal/layout are done as above; Cmd+F is the only one open.
