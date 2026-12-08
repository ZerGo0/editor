# Wave 4: diffmode

Package done: internal/git/diffmode. `go vet -gcflags=-e` clean, `go test` passes (all tests, 1 new), gofmt clean, `go tool mygo vet` clean, no `TODO(mygo 1.0)`.

## Exported API changes (old -> new)
- `Session`: `Options` value -> `SessionOptions{Whitespace *ui.Signal[git.WhitespaceMode]; ShowMoves *ui.Signal[bool]}` (package-level signals, default None / true).
  `Options` (plain value struct) is kept for snapshots. New `Session.Get() Options` (tracked read) and `Session.Set(Options)`.
  - reads: `diffmode.Session.Whitespace` -> `.Whitespace.Get()` (in bindings/handlers) or `.Peek()`.
  - writes: `diffmode.Session.Whitespace = m` -> `diffmode.Session.Whitespace.Set(m)` (app/config.go, gitui/persist.go, tests).
  - gitui/diffoptions.go: `action.Select("Ignore Whitespace", diffmode.Session.Whitespace, options, ...)` and `action.Checkbox("Show Moved Code", diffmode.Session.ShowMoves, ...)` take the signals as they are.
  - gitui tests `useSession`: `saved := diffmode.Session.Get(); t.Cleanup(func(){ diffmode.Session.Set(saved) }); diffmode.Session.Set(o)`. `diffChoice{mode: diffmode.Session}` -> `diffmode.Session.Get()` (or Peek both fields).
- `Controls(c, e)` -> `Controls(e)`. It binds itself to Session and the engine (spinner while busy, warning notice), so call it once in a view.
- `Engine.Install(func(c *ui.Context, a))` -> `Install(func(a editor.DiffAnnotation))`.
- `Engine.Busy/Filtered/Ready/Notice/Moves/Annotations`: same signatures, now read signals, so a binding, `ui.Show` or `ui.Watch` calling them follows the engine.
- New `Engine.Follow()`: call it once in the view that shows the diff (replaces the per-frame `eng.Refresh()` in the view body). A `ui.Watch` re-runs `Refresh` when Session, the engine's state, or the DiffState's texts/changes change; it stops when the view goes. `Refresh()` is still there for imperative use (tests, handlers).
- New `Engine.Texts() Texts` (`Texts{Old, New *editor.Buffer}`): the buffers the engine put in the DiffState; zero until ready.

## How callers wire a diff (gitui/diffview.go, multidiff/render.go, workspace/compare.go, prui, reviewui)
- A mounted `editor.DiffView(d)` keeps the buffers it was mounted with (checked: setting d.Old/d.New, or SetPatchFiles, after mount does not change what it shows). The engine swaps buffers on a whitespace mode change, so remount the view on `Texts`:
  `ui.DynamicOn(eng.Texts, func(t diffmode.Texts) { if t.New == nil { skeleton; return }; editor.DiffView(d)... })`.
- Annotations: `ui.WatchFunc(func() []editor.DiffAnnotation { return eng.Annotations(base()) }, func(a, _ []editor.DiffAnnotation) { d.Annotations = a; d.Refresh() }, nil)` (see TestMoveRowShowsAndJumps).
- Fields that depend on the engine, as `d.HunkActions = ops.enabled() && !eng.Filtered()`: set them in a `ui.Watch` and call `d.Refresh()` (the guide's "set a field, then call Refresh"). multidiff's `Entry.Frame` hook (per frame) has no 1.0 meaning: turn it into a Watch.
- The engine calls `d.Refresh()` itself after it changes d.Old/d.New/d.Editable.

## Patterns
- Global settings as package-level signals with `Get()/Set()` snapshot helpers on the struct.
- A toggle bound to a value that other controls also set (Session.Whitespace has 4 modes, the toggle only on/off): local `ui.NewSignal` + `ui.Watch` from the source + `.OnChange` (user clicks only) to write back. No two-way Watch (it would overwrite Trim with Ignore).
- Model state read by views: signals on the struct, made in the constructor; exported getters use `Get()`, internal logic uses `Peek()`.

## Behavior not kept / open
- Live edits while filtered (whitespace ignored): 0.10 re-checked `Source.Live.Version()` every frame. 1.0 MyGo has no public way to follow a lone Buffer's edits, and in filtered mode the DiffState shows patch buffers, not the live one. `Follow` picks the edit up on its next run (remount, Session or engine change). A caller that owns the live editor's `editor.State` can call `eng.Refresh()` from a `ui.Watch` on `st.Version()` to keep the old live re-filter while both are visible.
- Move row labels are built when the row comes into view; the engine clears moves before it recomputes them, so rows rebuild with new labels (same as before in practice).
