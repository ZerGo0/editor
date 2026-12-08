# Wave 7: internal/history

Package done: internal/history. `go vet -gcflags=-e` clean, `go test` (also -race) passes, gofmt clean, `go tool mygo vet` clean, no `TODO(mygo 1.0)`.
`go test ./internal/design -run 'TestDesignRules|TestNoMotion'` passes with the migrated files.

## Exported API changes
- None. `NewUI`, `Record`, `Renamed`, `Run`, `ShowHistory`, `PutLabel`, `Actions`, `Store` keep their signatures.
  `ShowHistory` passes a `func()` view to `host.OpenView` (the host interface already changed in its wave).
- Unexported: `UI.split` is a `*ui.Signal[float32]` (passed to `ui.Split`; saved with `Peek` in the project state).

## Patterns
- Page model in signals made in `newPage` (path, stale, loading, err, versions, selected key, disk, deleted, loaded, diffErr, diff).
  Errors and slices use `ui.NewSignalFunc(v, nil)` (== can panic on an error value).
- Async load + "stale" flag: `ui.Watch(p.stale.Get, ...)` in the mounted view reloads when `markStale` sets it (0.10 checked every frame).
- Per-frame "sync" functions become Watches in the view: selected hash -> load the version text; (current buffer, loaded, diff) -> build a new DiffState.
- Body switch on state -> `ui.DynamicOn(func() stateStruct, ...)` with a small struct key (kind + error / diff pointer); DynamicOn accepts keys with non-comparable errors.
- A DiffState that changes is remounted through the DynamicOn key (the diff pointer); `host.ConfigureDiff` runs once per mount, before `editor.DiffView`.
- Writes outside an event handler (test `drain`) flush at once, so set the signals that a Watch combines in an order whose middle states are harmless
  (loadedPage: data first, `selected` after `versions`, `loading` last).

## Behavior changed
- Relative times in the version rows ("just now", "5 minutes ago") are computed when the list loads (each reload, e.g. after a save), not every frame.
- `host.Buffer(path)` and `host.ConfigureDiff` are read when a Watch runs or the diff mounts. If the workspace's `Buffer` does not read signals,
  opening or closing the file in an editor while the history page shows is picked up at the next reload (save, label, revert), not at once.
  Editor setting changes (font, wrap) apply to the diff at its next mount.

## Open
- None in scope.
