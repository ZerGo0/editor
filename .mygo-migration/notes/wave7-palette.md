# Wave 7: internal/palette, internal/search/everywhere

Packages done: internal/palette, internal/search/everywhere. Each: `go vet -gcflags=-e` clean, `go test` passes (palette 7 tests, 1 new; everywhere 6), gofmt clean, `go tool mygo vet <dir>` clean, no `TODO(mygo 1.0)`.
internal/search/everywhere needed no code change (no UI; it only uses `palette.Item`, which is unchanged).

## Exported API changes (old -> new)

### palette
- New `palette.New() *Palette`. A zero `Palette` panics (it holds signals and a `*quickinput.State`).
  Workspace: `palette palette.Palette` (workspace.go:72) -> `palette *palette.Palette`, set with `palette.New()` in the constructor (before `w.palette.WindowKeys = ...` in search.go:59).
- `(p *Palette) View(c)` -> `View()` (already rewritten by the tool). Call it ONCE in the view (quickopen.go). It mounts the quick input while a mode is shown (`ui.DynamicOn` on the mode), and remounts it on every `Show` (new label, placeholder, empty text, query state).
- `Item.Leading`: `func(c *ui.Context)` -> `func()` (already done by the tool).
- `Palette.WindowKeys` is read when the quick input mounts (each `Show`), not every frame. Set it before `Show` (search.go already does it at setup).
- `IsOpen()`, `Label()`, `Query()` keep their signatures and now read signals with `Get`: they are tracked in bindings/memos/Watch (e.g. keys.go "inQuickOpen", surfacefocus.go, switcher.go can bind to them). In a view body wrap the call in a binding, or it is reported as untracked.
  gotoline.go:71 compared `w.palette.Query()` with `g.query` every frame: use `ui.Watch(func() string { return w.palette.Query() }, ...)` instead.
- Unchanged: `Show(Mode)`, `Close()`, `Move(delta)`, `Accept()`, `Static`, `Filter`, `Item`, `Action`, `Mode`.
- `Mode.Search`'s `done` writes a signal: call it on the UI thread (all callers in workspace call it synchronously). An async search must `c.Post(func(){ done(items) })`.

## Patterns
- Remount a quick input per "page": `ui.DynamicOn(mode.Get, func(m *Mode) { if m == nil { return }; quickinput.View(m.Label, ...) })` with a new pointer per Show.
- Search again on typing: `ui.Watch(state.Query.Get, func(q, _ string) { if q != searched { refresh() } })` inside the mounted body; `refresh` records `searched` so the first apply after Show does not search twice.

## Behavior not kept
- None found. Late results of an old query are still dropped (seq), Dismiss still runs on Close and on a replacing Show but not on accept, a disabled item still keeps the palette open, a row action still runs and searches again.

## Open
- None in scope.
