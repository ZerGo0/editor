# Wave 3: badge and field

Packages done: internal/design/badge, internal/design/field.
Each one: `go vet -gcflags=-e` clean, `go test` passes, gofmt clean, `go tool mygo vet <dir>` clean, no `TODO(mygo 1.0)`.

## Exported API changes (old -> new)

### badge
All functions lost the `c *ui.Context` first argument; nothing else changed:
`Avatar(name, size)`, `Count(n, o)`, `Decoration(status)`, `Keys(keys)`, `Tag(text, o)`, `TagWidth(text, o)`,
`CodeMark(e, text, o)`, `CodeMarkWidth(text, font)`. `Initials`, `KeyCaps`, `CountText` unchanged.
- All take plain values, read once. Where the value changes (a count, a key label), the caller wraps the badge:
  `ui.DynamicOn(func() int { return n.Get() }, func(n int) { badge.Count(n, o) })`.
- `TagWidth` and `CodeMarkWidth` use `ui.ShapeText`: callable anywhere (bindings, handlers), no window needed.

### field
- `TextInput(c, label, value *string, o) ui.Element` -> `TextInput(label, value *ui.Signal[string], o) *ui.TextInputElement`.
- `SearchInput(c, label, query *string, o) ui.Element` -> `SearchInput(label, query *ui.Signal[string], o) *ui.TextInputElement`.
- `TextArea(c, label, value *string, o) ui.Element` -> `TextArea(label, value *ui.Signal[string], o) *ui.TextAreaElement`.
  The concrete return type gives callers `.OnSubmit`, `.OnTextKey`, `.ReplaceText`, `.SetTextSelection`. Where a caller keeps one
  `ui.Element` for either kind (picker/query.go), use `.Element`. Element methods (`.Style`, `.Description`, `.Ref`) work as before
  but return `ui.Element`, so call the text methods first.
- `InputOptions.Error`, `AreaOptions.Error`, `SearchOptions.Error`: `string` -> `func() string` (nil = no error). The border color,
  `Invalid` and the alert message follow the func. Static: `func() string { return "..." }`; from a signal: `problem.Get`.
- `InputOptions.Disabled`, `AreaOptions.Disabled`, `SearchOptions.Disabled`, `Action.Disabled`: `bool` -> `func() bool` (nil = enabled).
- `Toggle.On`: `*bool` -> `*ui.Signal[bool]` (findwidget.Toggles/PreserveCase must pass signals).
- `Action.Run` is attached with `OnClick`; a disabled action gets no click.
- Unchanged: `ReadOnly`, `AutoFocus`, `Placeholder`, `Icon`, `MinLines`, `MaxLines`, `FontSize`, `Mono`, `ID`, `NoIcon`, `Swallow(text)`.
- Caller migration: `in.Changed()` -> `in.OnChange(fn)` (user edits only; use `ui.Watch` on the signal to follow app writes too);
  `in.Submitted()` -> `in.OnSubmit(fn)` (a TextArea submits on Cmd+Enter); `in.Shortcut(m, k)` -> `in.OnShortcut(m, k, fn)` or `in.OnKey`;
  `.Bind(&h)` -> `.Ref(&el)`; `in.Focused()` works in bindings and handlers; `in.FocusLeft()` -> `in.OnFocus(func(on bool){...})`.

## Patterns to copy
- One helper for both text kinds: a generic constraint `editable[T]` (field/swallow.go) lists the methods `*ui.TextInputElement` and
  `*ui.TextAreaElement` share (`TextSelection`, `ReplaceText`, `OnChange`).
- Error messages that come and go: keep the message element made and bind `.Hidden(func() bool {...})`, then call `in.ErrorMessage(msg)`
  once (a `ui.Show` would register a new message on each show).
- A conditional tooltip: `action.Tooltip(el, func() string {...})` returning "" shows no tip (MyGo only tips elements with a non-empty text).
- Size-dependent text: `size := el.Size()` then a `ui.NewMemo` reading `size.Get()` (TextArea placeholder cut to one line).
- Search Escape uses `in.OnKey` (chains with other OnKey handlers), not `OnTextKey`, so callers may still set their own `OnTextKey`.

## Behavior not kept
- None found. Escape in SearchInput still clears with an undoable `ReplaceText` only when the query is not empty, else the key goes on.
- A disabled field now shows MyGo's automatic half-opacity dimming on the whole field box (same as action buttons, see wave2).

## Open items
- Callers outside scope still use the old field/badge API (context argument, `*string`, `Error: string`, `Disabled: bool`, `*bool` toggles,
  `.Changed()`/`.Submitted()`/`.Bind`); the list is in `rg -n 'field\.(TextInput|TextArea|SearchInput|Toggle)' --type go`.
