# Wave 4: filediff

Package done: internal/design/filediff. `go vet -gcflags=-e` clean, `go test` passes (3 tests), gofmt clean, `go tool mygo vet` clean, no `TODO(mygo 1.0)`.

## Exported API changes (old -> new)
- `Header(c, o) ui.Element` -> `Header(o) ui.Element`; `Body(c, children)` -> `Body(children)`; `Counts(c, adds, dels)` -> `Counts(adds, dels)`.
- `HeaderOptions.Open`: `bool` -> `func() bool` (nil = closed). The toggle's icon, label ("Collapse <path>"/"Expand <path>"), tooltip, aria-expanded, card radius and bottom gap follow it. From a signal: `Open: open.Get`.
- `HeaderOptions.Viewed`: `bool` -> `func() bool` (nil = not viewed). The checkbox follows it through a `ui.Watch` (so give a func that reads signals, or the checkbox keeps its own state after the first click). `OnViewed(on)` runs on user clicks only (`OnChange`).
- `HeaderOptions.Actions`: `func(c *ui.Context)` -> `func()`.
- Unchanged: `Path`, `OldPath`, `Status`, `Adds`, `Dels` (plain ints, read once), `OnToggle`, `CountHidden`, `CardGap`, `Height()`.
- Callers: internal/multidiff/render.go (`Open: v.isOpen(e)` -> a func reading a signal; `h.Viewed = o.Viewed.IsViewed(...)` -> a func), internal/design/gallery_features.go (`o.Open = f.fileOpen` / `o.Viewed = f.fileViewed` -> signals' `.Get`).
- Counts that change after mount (multidiff: `CountUnknown` until `f.state.Stats()`): wrap the header or `Counts` in `ui.DynamicOn` keyed on the counts, or ask for a func option if remounting the header (it drops focus on the toggle) is a problem.

## Patterns
- State-dependent geometry: `s.When(closed, s.Radius(cardRadius))` after the base `s.Radius(r, r, 0, 0)`; extra padding `slot.Style(s.When(closed, cardPadding(CardGap)))`.
- A label that changes on a component with a static label parameter: pass `ui.Untrack(labelFn)` as the initial value, then chain `.Label(labelFn).Tooltip(labelFn)` (keeps `tt.Untracked()` empty).
- Bool option feeding a widget that needs `*ui.Signal[bool]`: local signal + `ui.Watch(o.Viewed, ...)` + `.OnChange` to report user changes.

## Behavior not kept
- None found.
