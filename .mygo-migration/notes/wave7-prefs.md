# Wave 7: internal/prefs

Package done: internal/prefs. `go vet -gcflags=-e` clean, `go test` passes (20 tests, 3 new), gofmt clean, `go tool mygo vet` clean, no `TODO(mygo 1.0)`.
`go test ./internal/design -run 'TestDesignRules|TestNoMotion'` passes.

## Exported API changes (old -> new)
- `&prefs.SettingsView{Store, Folder, OpenJSON, OpenFolderJSON}` -> `prefs.NewSettingsView(store, folder *settings.Store, openJSON, openFolderJSON func()) *SettingsView`.
  A zero SettingsView panics (it holds signals). The exported fields stay.
  Caller: internal/workspace/workspace.go:149.
- `&prefs.KeysView{Keys, Commands, OpenJSON}` -> `prefs.NewKeysView(keys *keymap.Store, commands *command.Registry, openJSON func()) *KeysView`.
  Caller: internal/workspace/workspace.go:150.
- New `(*SettingsView).Refresh()` and `(*KeysView).Refresh()`: call them after `settings.Store.Reload` / `keymap.Store.Reload` outside the view.
  settings.Store and keymap.Store are plain structs (no signals), so the views follow them through a revision signal. Their own edits bump it.
  All outside reloads (config file watcher, folder settings watcher, VS Code keymap import) end in `Workspace.SettingsChanged`:
  add `w.settingsView.Refresh(); w.keysView.Refresh()` there (internal/workspace/workspace.go:217). Without it, values, the modified bar,
  Reset buttons, problems and keybindings show the state of the last edit made in that view.
- `View(c)` -> `View()` (already rewritten by the tool). Call it once in a view (virtual.go does it in the tab view func).
- Unchanged: `Focus()` (works before the view mounts; applies at mount), `ShowFolder()`, `ToggleRecordKeys()`, `State()`, `Restore()`, `SettingsState`, `KeysState`.
- `SearchFocused()`: same signature; it reads `in.Focused()`, so it is tracked in a binding/memo/Watch (keys.go "inKeybindingsSearch" can stay in a handler).

## Patterns
- Plain store + revision signal: `store()`/`current()` read `rev.Get()` before the store, so every binding and memo that reads store values follows `Refresh`.
- Control bound to an outside value: `follow(read)` (common.go) is a local signal kept equal to `read()` by `ui.WatchFunc(..., nil)`; the control's `OnChange` writes the store and bumps rev, so a failed write puts the control back.
- Text setting with drafts: drafts are a copy-on-write `*ui.Signal[map[string]string]`; the field text follows the draft or the stored value; commit on `OnSubmit` and on blur (`ui.Watch(in.Focused, ...)`); Escape (`OnShortcut`) drops the draft.
- Width-dependent layout: `viewWidth` (from `list.ObserveWidth(root)`) with `narrow()`; structure switches with `ui.Show`/`ui.DynamicOn`.
- Key capture (recorder box, Record Keys in the search field): `OnKey` + `keymap.StrokeFor(ui.InputEvent{Kind: ui.InputKeyDown, ...from KeyEvent})`; a taken key types no text.

## Behavior changed / not kept
- Record Keys mode: 0.10 swallowed all typed text in the search field. Now the taken key downs type nothing, but a key that `StrokeFor` cannot name (KeyUnknown, no code) is not taken and can type its text.
- After Enter commits a valid value in a text setting, the field is no longer "editing" while it keeps the focus: an outside change to that setting now shows at once (0.10 kept the field text until blur).
- A setting row remounts when its "Also modified in Folder" note comes or goes (Note is read once by design.SettingRow). The search field of Keyboard Shortcuts remounts when the Record Keys shortcut label changes.
- Keybinding rows: Enter and double click record through `OnActivate` (0.10: row Enter shortcut + Item.OnDoubleClick). Row actions show on row hover or when the row is chosen (`s.GroupHover`/`s.When` on Invisible), as before.

## Open
- internal/workspace must switch to the constructors and call Refresh (above).
