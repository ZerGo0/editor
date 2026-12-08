# Wave 4: internal/design/detail

Package done: internal/design/detail. `go vet -gcflags=-e` clean, `go test` passes (TestPageLayout), gofmt clean, `go tool mygo vet` clean, no `TODO(mygo 1.0)`.

## Exported API changes (old -> new)
All functions lost the `c *ui.Context` first argument; option callbacks lost theirs.
- `Header(c, o)` -> `Header(o)`. `HeaderOptions.Editor/Actions/Meta/Toolbar`: `func(c *ui.Context)` -> `func()`.
- `HeaderOptions.Busy`: `bool` -> `func() bool` (nil = not busy). The progress bar follows it with `ui.Show`. Callers: internal/prui/detailview.go:77 and internal/issueui/detailview.go:45 (`Busy: d.busy != "" || d.loading` -> a func that reads the signals that replace those fields).
- `HeaderOptions.Title`, `Number` stay plain values, read once. If they change after mount (title edit, reload), the caller remounts the header (`ui.DynamicOn` keyed on the PR/issue).
- `Body(c, label, width, body)` -> `Body(label, width, body)`; `Page(c, body)` -> `Page(body)`; `Centered(c, body)` -> `Centered(body)`; `Loading(c, label)` -> `Loading(label)`; `Failed(c, title, err, retry)` -> `Failed(title, err, retry)`.
- `Card(c, title, o, body)` -> `Card(title, o, body)`; `CardOptions.Actions`: `func(c)` -> `func()`. `CardOptions.Count` stays a plain int, read once: wrap the card in `ui.DynamicOn` on the count if it changes.
- `Property(c, label, values, action func(c))` -> `Property(label, values, action func())`.
- `Field(c, label, control)` -> `Field(label, control)`.
- `Comment(c, o, body)` -> `Comment(o, body)`; `CommentOptions.Actions`: `func(c)` -> `func()`. Callers that passed `c.Key(i)` (prui/detailview.go:570, issueui/detailview.go:204) key the rows with `ui.For` instead.
- `Activity(c, actor, text, when)` -> `Activity(actor, text, when)`.

## Patterns
- Static shapes as package-level `s.Of` bundles; colors added at build time from `token.Of()`.
- Text that wrapped with `.Wrap()` in 0.10 needs no attribute: `ui.Text` wraps by default in 1.0.

## Behavior not kept
- None found.

## Open
- None in scope.
