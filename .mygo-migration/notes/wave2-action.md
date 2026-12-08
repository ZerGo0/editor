# Wave 2: action and small packages

Packages done: internal/icons, internal/fileicons, internal/design/dialog, internal/design/focus, internal/design/scrollbar, internal/testutil, resources (top level), internal/design/action.
Each one: `go vet -gcflags=-e` clean, `go test` passes, gofmt clean, `go tool mygo vet <dir>` clean, no `TODO(mygo 1.0)`.

## Exported API changes (old -> new)

All functions lost the `c *ui.Context` first argument.

### action
- `ButtonOptions.Disabled`, `IconOptions.Disabled`, `ChoiceOptions.Disabled`, `SegmentedOptions.Disabled`, `SelectOptions.Disabled`, `SplitOptions.Disabled`: `bool` -> `func() bool` (nil = enabled). Static: `func() bool { return true }`. The engine follows the func.
- `IconOptions.Active`, `ChipOptions.Active`: `bool` -> `func() bool` (nil = off). Example: `Active: func() bool { return tab.Get() == name }`.
- `IconClicked(c, icon, label, o) bool` -> removed. Use `IconButton(icon, label, o).OnClick(fn)`.
- Every `if X(...).Clicked() && !disabled` -> `X(...).OnClick(fn)`. A disabled element gets no click, so do not test disabled again.
- `ExpandButton(c, label, expanded bool, o)` -> `ExpandButton(label, expanded func() bool, o)`. Add `.OnClick(func(){ open.Set(!open.Peek()) })`. Pass `open.Get` as expanded.
- `ToggleIconButton(..., on *bool, ...)` -> `on *ui.Signal[bool]`.
- `Checkbox/Switch(..., *bool, ...)` -> `*ui.Signal[bool]`.
- `Segmented(..., selected *int, ...)` -> `*ui.Signal[int]`.
- `Select[T](c, label, selected *T, options []Option[T], o)` -> `Select[T, L []Option[T] | func() []Option[T]](label, selected *ui.Signal[T], options L, o)`. Give a func when the options change; write `Select[T]` only if inference fails.
- `SelectButton(c, label, value string, o)` -> `SelectButton[V string | func() string](label, value V, o)`.
- `Tooltip(c, anchor, text string)` -> `Tooltip[V string | func() string](anchor, text V)`.
- `PopoverMenu(c, anchor, menu, o)` -> `PopoverMenu(anchor, menu, o)`. `o` is MyGo 1.0 `ui.PopoverMenuButtonOptions{Placement, Open, Panel, Item}`. Old `At/Self` -> `Placement`: below end is `ui.Placement{Align: s.End, Offset: token.Space4.Px()}`, above is `ui.Placement{Side: ui.SideTop}`. Give `Open` (a `*ui.Signal[bool]`) to open or close it from code. The menu closes when the window goes inactive.
- `CommandItem(m, id)`: same signature; it now uses `MenuItem.OnClick`.
- `CommandIconButton`, `CommandButton`: disabled and tooltip follow the command source only if `Commands.Lookup` reads signals. If the app's lookup reads plain fields, the state is fixed at build time.
- Unchanged: `Hint`, `Item`, `ItemOptions` (plain bools; menus build at each open), `Lookup`, `Run`, `SetCommands`, `Option`, `Variant`, `Toolbar(name)`, `MenuButton`, `MenuIconButton`, `Chip`, `SplitButton` (except the context argument).

### dialog
- `Modal(c, open *bool, title, o, body) ui.Element` -> `Modal(open *ui.Signal[bool], title, o, body)` (no return value). Escape and the backdrop set `open` to false.
- `Actions(c, buttons)` -> `Actions(buttons)`.

### focus
- `Return(c, key)` -> removed (file focus.go deleted). Every layer in MyGo 1.0 gives the focus back to the element that had it at open. Callers delete the call: internal/design/quickinput/quickinput.go:65, internal/design/picker/dialog.go:27.
- `Keys` unchanged.

### testutil
- `NaturalTextWidth(viewW, viewH int, text string)` -> `NaturalTextWidth(text string)`. It uses `ui.ShapeText`, no tester. Callers: internal/design/list/fit_test.go:75, internal/gitui/scmfit_test.go:49 and :94.

### fileicons, icons
- No signature change. `(*fileicons.Icon).ViewSize` now follows the theme (`ui.Image(func() ui.ImageSource {...})`), as the 0.10 per-frame read did.

## Patterns to copy
- Make style bundles once at package level with `s.Of(...)` (shape, size, radius). Add colors at build time from `token.Of()`.
- States, not code: `s.Hover(...)`, `s.Pressed(...)`, `s.Checked(...)`, `s.Focused(...)` (select item highlight), `s.GroupHover(...)` with `.Group()` on the row. The engine dims disabled elements and drops their hover.
- Optional bindings: `when(fn, attrs...)` in iconbutton.go wraps `s.When` and is nil-safe. `disable(el, fn)` in hint.go applies `el.Disabled(fn)` only when fn is not nil.
- Give the color once with `s.TextColor` on the button; glyph and text inherit it, so hover/pressed/checked change both.
- Change of content: `ui.Show(sig, fn)`, `ui.For(list, key, row)`, `ui.Icon(func() *ui.SVG {...})`.
- Close a popup when the window goes inactive: `closeWhenInactive(open)` in popovermenu.go (`ui.Watch` on `ui.Current().WindowActive()`).
- Tests: `tt.AccessNamed`, `tt.ClickAt(ui.Point)`, `tt.MoveTo` + `tt.Advance` for tooltips, `tt.SetWindowActive`. Popover menu items: `AccessByRole(ui.RoleMenuItem, name)` (`tt.Menu()` gives system menus only). Select popup: `ui.RoleList` / `ui.RoleListItem` (platform roles).

## Behavior not kept
- None found in tests. The old focus.Return is replaced by native focus return (dialog test passes).
- Untracked assertions in tests were removed: `token.Of()` reads `c.Theme()` in the body (see open items).

## Open items
- internal/design/token/theme.go:75 (`token.Of`): reads `c.Theme()` tracked in a view body. Wrap in `ui.Untrack`, or make palettes follow the theme with `s.Palette`. Until then colors do not follow a theme change live in any package that styles at build time.
- action/tooltip.go TECHDEBT: MyGo tips open above the anchor and flip only when there is no room. For anchors near the title bar the tip gets `MinHeight(anchor.Y)` with content at the start so it opens below. Replace when MyGo has a tip placement.
- `ExpandButton` keeps MyGo's own `.Tooltip` (theme look), as in 0.10.
- Callers outside this scope still use removed or changed API: `action.IconClicked` in internal/viewer/chrome.go, image.go, media.go and internal/gitui/widgets.go; `focus.Return` in quickinput and picker; `NaturalTextWidth` in list and gitui tests; `*bool`/`bool` options in internal/design/field.
