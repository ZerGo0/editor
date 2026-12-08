# Design system

The editor UI follows VS Code's workbench (Dark Modern and Light Modern) with macOS touches. Everything visual comes from `internal/design`. Feature code says *what* a thing is; the design packages decide how it looks.

## Build a view in 5 lines

A view runs once. State that changes lives in signals, and components take signals or funcs for what changes after they show.

A sidebar view with a title, a toolbar, a list and an empty state:

```go
pane.ViewTitle("Source Control", pane.TitleOptions{Actions: func() {
	action.CommandIconButton(icons.Refresh, "git.refresh")
}})
list.View(v.files, func(f file) string { return f.Path }, list.ViewOptions[file, string]{Label: "Changes", Select: v.chosen, Empty: func() {
	feedback.Empty(feedback.EmptyOptions{Icon: icons.GitBranch, Title: "No changes"})
}}, func(f file) list.Item { return list.Item{Label: f.Name, Icon: icons.File, Git: f.Status} })
```

A settings page:

```go
design.Page("Editor", func() {
	design.Setting("Word Wrap", "Controls how lines should wrap.", func() {
		action.Switch("Word Wrap", s.wrap, action.ChoiceOptions{})
	})
})
```

Stacked, collapsible, resizable sections:

```go
pane.Stack(&v.panes, []pane.Pane{
	{ID: "changes", Title: "Changes", Count: v.changeCount, Body: v.changes},
	{ID: "stashes", Title: "Stashes", Body: v.stashes},
})
```

A quick pick:

```go
ui.Show(v.picking, func() {
	quickinput.View("Go to File", v.pick, v.items, quickinput.Options{Placeholder: "Search files by name",
		OnAccept: func(i int, alt bool) { v.open(i) }, OnClose: func() { v.picking.Set(false) }})
})
```

Theme and commands, once at the window root:

```go
action.SetCommands(commandSource)
design.Root(v.settings, v.content)
```

## Rules

### MUST

1. Take every visual value from `internal/design/token`: color roles from `token.Of()`, and spacing, sizes, radii, strokes, opacity, type, motion, elevation and layers from the named tokens. If a value is missing, add a token there. Do not write a literal.
2. Build buttons, inputs, rows, lists, trees, section headers, view titles, toolbars, tabs, status items, badges, empty, loading and error states, notices, menus and quick picks with the design components. Do not draw them with `ui.ButtonBase`, `ui.TextInput`, `ui.Row` and colors.
3. Give every interactive element a label. Icon-only controls get a tooltip; when a shortcut exists, the tooltip shows it (`Label (⌘K)`). Prefer command IDs (`action.CommandIconButton`, `action.CommandItem`): they get the title, keys and enabled state from the command registry.
4. Show hover, pressed, focus-visible and disabled states. The components do this. Custom elements must match them with style states (`s.Hover`, `s.Pressed`, `s.FocusVisible`, `s.Disabled`, `s.Checked`, and `s.GroupHover` on a `.Group()` row), not with code that reads the state.
5. Support dark, light, high contrast and the system accent. Never branch on the appearance in feature code.
6. Show a loading, empty and error state for every view that loads data (`feedback.Loading`, `feedback.Empty`, `feedback.Error`). Never block the UI thread.
7. Keep text at WCAG AA: 4.5:1 for text, 3:1 for icons, focus rings and large text. The palette tests enforce it for every role.
8. Do not animate. Every change shows on the next frame: no fades, slides, eases or element transitions. `design.Root` ends MyGo's theme cross-fades when it sets the theme. `TestNoMotion` fails on `ui.Animate`, `ui.Transition`, `ui.ContentTransition`, `ui.Animation`, `ui.SpringOptions`, `ui.Smooth`/`Snappy`/`Bouncy`, `ui.NewAnimated`, `ui.NewAnimatedColor`, `ui.Spring`, `ui.Keyframes`, `ui.NewTimeline`, `s.Enter`, `s.Exit`, `.ContentTransition` and `.ChildExit`. Only progress indicators and the caret blink move.
9. Keep `go test ./internal/design` green. `TestDesignRules` fails on raw colors (`s.RGB`, `s.RGBA`, `s.Hex`, `s.Oklch`, `s.P3`, `s.Color{}`), raw numbers in visual style attributes (`s.Padding(4)`, `s.Gap(8)`) and element setters, raw MyGo widgets and direct theme reads (`c.Theme()`, `s.Palette`) in feature packages.

### SHOULD

1. Use VS Code's wording where VS Code has the same feature ("Stage Changes", "Go to File...", "Collapse Folders in Explorer").
2. Write UI text in title case for commands, buttons and menu items, and sentence case for descriptions, messages and placeholders. Keep labels short and without a final period. Use "..." on actions that ask for more input.
3. Keep density compact: 22 px rows and headers, 35 px titles and tabs, 16 px icons, 13 px body text.
4. Align content to the 4 px grid. Indent tree levels by `token.IndentStep`. Align view content to `token.PadView`.
5. Show row and section actions on hover and on keyboard focus only.
6. Put one primary button on a surface at most. Use ghost buttons in dense areas.
7. Add a component to `internal/design` when a pattern shows up in two features, or when it needs states, labels or keyboard handling. Add it with a gallery entry and a test.

### Escape hatch

When a literal is truly needed (for example, a value that a file format dictates), put `//design:allow <reason>` on the same line or the line above. The reason is required. `TestDesignRules` prints each violation with its file, line and fix.

## Principles

- **Meaning in, look out.** Callers pass a variant, a tone (`token.ToneError`), a git status or a command ID. Components choose colors, sizes and states.
- **Correct by construction.** Tokens are typed (`token.Space`, `token.Size`, `token.Radius`, `token.Stroke`, `token.Opacity`, `token.TextStyle`, `token.Layer`, `token.Elevation`). They have no exported constructors, so a raw number does not compile where a token is expected. Components that need a label take it as a parameter.
- **Theme from the window.** `token.Of()` returns the palette of the theme in use, so no component takes a theme argument. Read it once at the start of a component. `design.Root` makes the window content again when the palette changes, so colors need no bindings.
- **VS Code first, macOS polish.** Metrics and colors follow VS Code. Native touches: system accent, high contrast, popover menus, inset title bar. No motion.

## Tokens

The primitive scale (`token.Space2`...`token.Space32`, `token.Radius2`...`token.RadiusFull`, `token.Stroke1`, `token.Stroke2`) exists for the design packages. Feature code uses the semantic roles below.

### Spacing (`token.Space`)

| Token | Value | Use |
| --- | --- | --- |
| GapTight | 2 | Icon buttons in a toolbar, keycaps in a chord |
| GapInline | 4 | Icon to label, chips |
| GapRowIcon | 6 | Icon to label in rows, tabs, label to description |
| GapControl | 8 | Between buttons and controls |
| GapStack | 8 | Between rows of a form or a stack |
| GapGroup | 12 | Between groups in a view |
| GapSection | 16 | Between sections of a page |
| PadRow | 8 | Row and header side padding |
| PadView | 20 | View content inset (sidebar views, pages) |
| PadPanel | 12 | Panel and dialog padding |
| PadPopover | 4 | Popover, menu and quick input padding |
| PadControlX / PadControlEnd | 8 / 4 | Select and small button sides |
| PadButtonX | 12 | Button sides |
| PadInputX / PadInputY / PadInputEnd | 6 / 4 / 2 | Text input insets |
| PadBadgeX / PadChipX / PadKeyX | 4 / 6 / 4 | Badge, tag and keycap sides |
| PadNoticeX / PadNoticeY | 8 / 6 | Notice insets |
| PadStatusItemX | 6 | Status bar item sides |
| PadTabX | 12 | Tab start |
| PadEmpty / PadLoading | 24 / 12 | Empty and loading state insets |
| IndentStep | 8 | Tree indent per level |
| OffsetPopover / OffsetQuickOpen | 2 / 4 | Gap below an anchor, below the title bar |

### Sizes (`token.Size`)

| Token | Value | Token | Value |
| --- | --- | --- | --- |
| RowHeight | 22 | IconSize | 16 |
| HeaderHeight | 22 | IconSizeSmall | 14 |
| ViewTitleHeight | 35 | IconSizeGlyph | 12 |
| TabHeight | 35 | IconSizeLarge | 32 |
| TitleBarHeight | 35 | IconButtonSize | 22 |
| StatusBarHeight | 22 | ToggleSize | 22 (the hit target minimum) |
| ToolbarHeight | 28 | CheckboxSize | 16 |
| ControlHeight | 26 | SwitchWidth / Height / Knob | 28 / 16 / 12 |
| ControlHeightSmall | 22 | SplitArrowWidth | 24 |
| HitTargetMin | 22 | ActivityItem | 32 |
| AvatarSize | 20 | BadgeHeight / BadgeSmall | 18 / 14 |
| TagHeight | 18 | KeyCapHeight / KeyCapMinWidth | 18 / 18 |
| DecorationWidth | 16 | DirtyDotSize | 8 |
| TwistieWidth | 16 | SashSize | 4 |
| ScrollbarSize | 10 | ProgressHeight | 2 |
| PaneMinHeight | 66 | SidebarMinWidth | 170 |
| PanelMinHeight / PanelMinWidth | 77 / 300 | TabMinWidth | 80 |
| EditorMinWidth / EditorMinHeight | 220 / 70 | SplitMinPane | 40 |
| SashKeyStep | 10 | | |
| PopoverMaxWidth | 320 | DialogWidth | 440 |
| QuickInputWidth | 600 | CommandCenterWidth / MinWidth | 600 / 160 |
| EmptyStateWidth | 280 | NoticeMaxWidth | 480 |
| TooltipMaxWidth | 300 | QuickInputRows (count) | 20 |
| TagMaxWidth | 160 | | |
| ReferencePeekHeight | 360 | PeekListMinWidth / PeekPreviewMinWidth | 100 / 200 |

### Radii, strokes, opacity

| Token | Value | Use |
| --- | --- | --- |
| RadiusNone | 0 | Bars, tabs |
| RadiusInline | 2 | Checkboxes, inline toggles, menu rows |
| RadiusControl | 4 | Buttons, inputs, icon buttons, rows, keycaps |
| RadiusCard / RadiusPopover / RadiusDialog | 6 | Cards, menus, quick input, dialogs, command center |
| RadiusPill | full | Badges, tags, avatars, switches |
| BorderWidth / SeparatorWidth | 1 | Borders, separators |
| FocusRingWidth / FocusRingOffset / FocusRingOffsetOuter | 1 / 1 / 2 | Focus ring |
| IndicatorWidth / IndentGuideWidth | 1 | Active tab and activity indicators, tree guides |
| KeyCapBottomWidth | 2 | Keycap bottom edge |
| OpacityHidden / OpacityDisabled / OpacitySeparator | 0 / 0.4 / 0.4 | Hidden actions, disabled, split separator |
| OpacityDragGhost / OpacityTintFill / OpacityTintBorder | 0.6 / 0.18 / 0.6 | Drag image, tag fill and border |

### Type (`token.TextStyle`)

| Style | Size | Line | Weight | Notes |
| --- | --- | --- | --- | --- |
| TextBody | 13 | 16 | 400 | Default UI text |
| TextStrong | 13 | 16 | 600 | Setting titles, emphasis |
| TextLabel | 12 | 16 | 400 | Descriptions, status bar, inputs' errors. Rises 1 px in single lines |
| TextParagraph | 12 | 18 | 400 | Muted |
| TextCaption | 11 | 14 | 400 | Muted captions |
| TextTitle | 11 | 14 | 700 | Uppercase view and section titles |
| TextHeading | 15 | 20 | 600 | Page and dialog headings |
| TextBadge | 11 | 14 | 600 | Count badges |
| TextMono | 12 | 16 | 400 | Menlo, code and hashes |

Line heights are whole px (`FixedLineHeight`), so text boxes stack on whole pixels at scale 1.

Use `design.Text(s, token.TextCaption)` in feature code. It applies the size, weight, case, family and the right text color. Give a `func() string` for text that changes. In design code, `token.TextBody.Attr()` is the text style as a style attribute.

### Delays, depth and layers

| Token | Value |
| --- | --- |
| TooltipDelay / EditorHover / SpinnerDelay / LongPress | 400 / 300 / 150 / 400 ms (delays, not animations) |
| ElevationPopover / ElevationDrag / ElevationDialog | y 2 blur 8 / y 2 blur 8 / y 4 blur 16, palette shadow color |
| LayerBase / Sticky / DropTarget / Popover / QuickInput / Toast / Tooltip | 0 / 10 / 20 / 100 / 200 / 300 / 400 |

### Colors (`token.Of()`)

| Group | Roles | Dark Modern | Light Modern |
| --- | --- | --- | --- |
| Layer | TitleBar, ActivityBar, SideBar, Panel, StatusBar, TabBar | #181818 | #F8F8F8 |
| Layer | Editor | #1F1F1F | #FFFFFF |
| Layer | Input | #313131 | #FFFFFF |
| Text | Primary, Secondary, Muted, Disabled, Link, Selection | #CCCCCC, #9D9D9D... | #3B3B3B, #616161... |
| Accent | Base, Hover, Text, Focus | #0078D4 | #005FB8 |
| List | Hover, ActiveSelection, InactiveSelection, Highlight, PickSelection, IndentGuide, Drop | #2A2D2E, #04395E, #37373D | #F2F2F2, #E8E8E8 |
| Control, Border, Tab, Bar, Menu, Badge, Key | Component states | VS Code values | VS Code values |
| Severity | Error, Warning, Info, Success and their notice backgrounds | #F48771, #CCA700, #3794FF, #3FB950 | #C72E0F, #855F00, #0066BF, #2E7D32 |
| Git | Added, Modified, Deleted, Renamed, Untracked, Ignored, Conflict, Submodule | VS Code, lifted for AA | VS Code, darkened for AA |
| Diff | Inserted/Removed line and text, gutter colors | VS Code | VS Code |

The exact values live in `token/dark.go` and `token/light.go`. `token.For` derives accent roles from the macOS accent color and raises contrast for high contrast mode. It then nudges any role below AA until it passes. Use `p.Tone(t)` and `p.GitColor(s)` instead of picking severity or git fields by hand.

## Components

Components take the label first, then any bound value, then data, then an options struct whose zero value is the right default. A bound value is a signal (`*ui.Signal[bool]`, `*ui.Signal[string]`). An option that changes after the component shows is a func (`Disabled: func() bool`); nil means off. Call a component once in a view. Most return `ui.Element`: add layout with `.Style(s.Grow(1))`, but do not restyle it. Attach handlers to the result, as `.OnClick(fn)`. A component that needs window services calls `ui.Current()` itself.

### action

- `Button(label, ButtonOptions{Variant, Icon, Keys, Tooltip, Disabled, Small, ID})`: Secondary (default), Primary, Ghost. `Disabled` is a `func() bool`. A disabled button gets no click.
- `IconButton(icon, label, IconOptions{Keys, Tooltip, Active, Disabled, KeepFocus, Tone, ID})`, `MenuIconButton(..., menu)`, `ToggleIconButton(icon, label, on, IconOptions{})` with `on` a `*ui.Signal[bool]`. `Active` and `Disabled` are funcs. `KeepFocus` leaves the focus in the field the button acts on.
- `ExpandButton(label, expanded func() bool, IconOptions{})`: a chevron as high as its row that shows or hides a part, such as Toggle Replace in the find widget. Toggle the state in `.OnClick`.
- `SplitButton(label, SplitOptions{..., Menu})`: the main button plus a chevron menu. `MenuButton(label, ButtonOptions{}, menu)`, `PopoverMenu(anchor, menu, ui.PopoverMenuButtonOptions{Placement, Open})`.
- `Checkbox(label, checked, ChoiceOptions{Description, Disabled, ID})`, `Switch(label, on, ChoiceOptions{})`: `checked` and `on` are `*ui.Signal[bool]`.
- `Select(label, selected, options, SelectOptions{Disabled, ID, Width})`: `selected` is a `*ui.Signal[T]`; `options` is a `[]Option[T]{{Value, Label}}`, or a func when the options change. `SelectButton(label, value, SelectOptions{})`, `Segmented(label, selected, labels, SegmentedOptions{})`, `Chip(label, ChipOptions{Active, Count})`.
- `Tooltip(anchor, text)`: the design tooltip; a func text that returns "" shows none.
- `Item(m, label, ItemOptions{Icon, Mods, Key, Detail, Checked, Disabled, Danger, ID})`: a menu item. Menus are made each time they open, so their options are plain values.
- Commands: `SetCommands(src)`, `Lookup(id)`, `Run(id)`, `CommandIconButton(icon, id)`, `CommandButton(id, variant)`, `CommandItem(m, id)`. An unknown ID shows its ID and is disabled. The title, keys and enabled state follow the source only when its `Lookup` reads signals.

```go
action.Button("Commit", action.ButtonOptions{Variant: action.Primary, Keys: "⌘↩", Disabled: v.cannotCommit}).OnClick(v.commit)
```

### field

- `TextInput(label, value, InputOptions{Placeholder, Error, Icon, Toggles, Actions, Disabled, ReadOnly, AutoFocus, ID}) *ui.TextInputElement`: `value` is a `*ui.Signal[string]`. `Error` is a `func() string` ("" for none) and `Disabled` a `func() bool`.
- `TextArea(label, value, AreaOptions{..., MinLines, MaxLines}) *ui.TextAreaElement`: grows with its text. Cmd+Enter submits.
- `SearchInput(label, query, SearchOptions{..., Toggles, NoIcon}) *ui.TextInputElement`: clear button, Escape clears.
- Handlers go on the result: `.OnChange(fn)` for user edits, `.OnSubmit(fn)`, `.OnKey(fn)`. Keep the element with `.Ref(&el)` and call `el.Focus()` from a handler.
- `Toggle{Icon, Label, Keys, On}` with `On` a `*ui.Signal[bool]`: inline toggles such as Match Case. `Action{Icon, Label, Keys, Disabled, Run}`: a trailing icon button after the toggles. In a multi-line box, toggles and actions centre on the first line. The error shows below the box and is announced.

### list

- `View(items, key, ViewOptions[T, K]{Label, Empty, Select}, func(T) Item) *ui.ListElement[T, K]`: a keyed, virtual list. `items` is a `[]T`, a `func() []T`, or a signal or memo of one.
- `Tree(roots, key, children, ViewOptions[T, K]{Label, Select, Expanded}, func(T) Item) *ui.TreeElement[T, K]`: `children` returns nil for a leaf and a slice (maybe empty) for a branch. `Expanded` is a `*ui.Set[K]` of the open keys.
- The row function runs once, when the row shows. MyGo makes a row again only when its `T` changes under its key. So put all that a row shows into `T`; a plain field that the row function reads never updates the row.
- `Item{Label, Matches, Description, Aside, Icon, Leading, Git, Count, Strike, Muted, Tooltip, Actions, Menu, OnClick, OnDoubleClick, OnAuxClick, Drop}`. `Leading`, `Trailing`, `Content` and `Actions` are `func()`. `Drop` gets the row element once and returns a reader of "a drag is over".
- `ViewOptions[T, K]{Label, RowLabel, Empty, Tree, Guides, Height, Select, SelectMany, Expanded}`: give the selection here (`Select *ui.Signal[K]`, `SelectMany *ui.Set[K]`), not with `.Select` on the result. Chain other things on the result: `.OnActivate(fn)` (Enter and double click), `.ScrollTo(i, s.Start)`. `View` and `Tree` grow to fill the column; set `Height` for a fixed height. `RowLabel` names a row for VoiceOver and type-to-select; by default it is the label, Git status, description, aside and count of the item.
- `Row(State{Row, Focused, Width}, item)` draws one row inside a custom `ui.List` (set `.SelectionColor(s.Transparent)` on that list), or alone with `State{}`.
- `Aside` is a muted text at the right end of the row, at most `AsideMaxPercent` (40 %) of the row width, so the label keeps about 60 %.
- Selection, focus outline, hover, indent guides (on hover and focus), twistie, highlight ranges, git decoration, count and drop target come for free. Actions show on hover and on the focused row.
- `Spans(label, matches, color, highlight)` for match highlighting elsewhere.

### pane

- `ViewTitle(title, TitleOptions{Actions, ShowActions, Busy})`, `Header(title, open, SectionOptions{Count, Actions, ShowActions, Busy, Border})`, `Section(title, open, SectionOptions{}, body)`: `open` is a `*ui.Signal[bool]`; `Count` is a `func() int` and `Busy` a `func() bool`.
- `Stack(&st, []Pane{...})` with `st := NewStackState()`: stacked sections with sashes; open sections share the height. A sash takes the focus; the arrows move it, and a double click or Enter shares the height evenly again. `StackState.Collapsed` and `Weights` are signals of maps: save them to keep the layout, and set a new map to change them (never change a map in place). `Pane.Count` and `Pane.Busy` are funcs.
- `Split(&SplitState{}, size, SplitOptions{Label, Vertical, Percent, FirstMin, SecondMin, Reset, Snap, Hidden, Divider}, first, second)`: two panes and a sash, as VS Code's split view. `size` is a `*ui.Signal[float32]`: the first pane's size in DIPs, or its share of the room with `Percent`. Split writes it as the user drags. Each pane keeps its minimum (`SplitMinPane` when zero). With `Snap`, dragging that pane below half its minimum hides it (`Hidden`, a `*ui.Signal[bool]`); while the drag goes on, the sash stays at the edge, so dragging back shows it. `Reset` is the size a double click or Enter restores. `Divider` draws a 1 px line between the panes (editor groups). `SplitState.Total()` is the room the split has now, for commands that resize by DIPs; call it from a handler.
- `Sash(SashOptions{Label, Rows, OnResize})`: the handle alone, for an edge that resizes a view (peek height, find widget width, table columns). The caller places it with `.Style(s.Position(s.Absolute), ...)`. `OnResize` gets each move (`Delta`, from a drag or the arrows by `SashKeyStep`), whether a drag holds it, and `Reset` for a double click or Enter.
- `Toolbar(label, children)`, `Separator(vertical)`.

### chrome

- `NavButton(icon, commandID, history)`: back and forward. Disabled when the command is; right-click or long-press opens the history menu.
- `CommandCenter(text, commandID, pathMenu)`. `CommandCenterBounds()` gives its place in the window; call it from a handler, binding or effect.
- `ActivityBar(label, selected, items, onSelect)` and `ViewTabs(label, selected, tabs, onSelect)`: `selected` is a `*ui.Signal[int]`, `items` a func that reads the signals the items come from, and `onSelect` runs on a user choice.
- `TabStrip(selected, tabs, TabStripOptions{Label, OnSelect, OnClose, Menu, Actions, Drop})`: dirty dot, close on hover and on the active tab, preview italics, pinned, git color. `tabs` is a `func() []Tab`. `Drop` gets each tab once and returns a reader of the drop mark.
- `Breadcrumbs(label, []Crumb{{Label, Icon, Menu, Focus, Open}})`, `StatusItem(text, StatusOptions{Icon, Busy, Tooltip, Tone, Command, Menu})`. `Busy` shows a spinner in place of the icon while work runs. Their values are read once: make them again with `ui.DynamicOn` when they change.

### badge

- `Count(n, CountOptions{Accent, Small, Label})` (caps at 999+), `Decoration(gitStatus)`, `Tag(text, TagOptions{Tone, Icon, Tooltip})` (cut with an ellipsis at `TagMaxWidth`; a cut tag shows its full text as a tooltip), `Avatar(name, token.AvatarSize)`, `Keys("⌘K ⌘S")`. Badges take plain values: when a value changes, wrap the badge in `ui.DynamicOn`.

### feedback

- `ProgressBar(label)` (2 px, indeterminate), `Progress(label, value)` (`value` from 0 to 1, or `Indeterminate`; give a func or a signal for a value that changes), `Spinner(label)`, `LoadingPane(text)`.
- `Task(label, TaskOptions{Value, Cancel, Keys, OnCancel})`: long work that the user can stop. A row with the label and a Cancel button over a 2 px bar. `Value` is a `func() float64`; nil is indeterminate.
- Skeletons: `Skeleton(label, body)` renders `body` in the skeleton theme after `token.SpinnerDelay`: text becomes bars, icons become squares, colors turn gray. Pass the view's own layout with mock data of the same shape (the real counts when known), not a hand-built copy. `CodeSkeleton(label, lines, configure)` and `DiffSkeleton(label, adds, dels, configure)` render the real editor and diff viewer with mock text; `SkeletonCode` and `SkeletonDiff` make that text. A view that renders an editor itself calls `SkeletonEditor(st)` after it configures the state. Inside a skeleton, `token.Of().IsSkeleton()` is the loading flag: skip focus and other side effects.
- `Empty(EmptyOptions{Icon, Title, Message, Code, Action, OnAction, Link, OnLink})`, `Error(title, err, retry)`.
- `Notice(NoticeOptions{Tone, Text, Action, OnAction, OnDismiss})`, `Toast(ToastOptions{Tone, Title, Message, Action, OnAction})` (from a view, handler or effect), and `ToastHost(ToastHostOptions{})` once in the window.
- `HoverCard(anchor, text, body)`: a card beside the anchor, with tooltip timing. `text` is the anchor's description and must not be empty.

### filediff

- `Header(HeaderOptions{Path, OldPath, Status, Adds, Dels, Open, OnToggle, Viewed, OnViewed, Actions})`: `Open` and `Viewed` are `func() bool`. the sticky header of one file in a stacked diff: chevron, status letter, dimmed folder and strong name, `+/-` counts, a Viewed checkbox and a toolbar of actions. `Counts` draws the two counts alone; `Height` is the header's total height.

### quickinput

- `View(label, st, items, Options{Placeholder, Busy, Empty, OnAccept, OnAction, OnClose})` with `st := NewState()` and `items` a `func() []Item`: it shows while the view that calls it is mounted, so wrap it in `ui.Show`. It is as wide as the command center bar (at least `QuickInputMinWidth`, centered on the bar) and directly below it, aligned to the bar's left and right edges; 600 px under the title bar when the bar is not shown. Up, Down, Enter, Escape and click outside.

### picker

- `Dialog(label, DialogOptions{Layout, Shortcuts, WindowKeys, OnClose}, body)`: a modal popup centered in the window, 800 px wide (it shrinks with the window and keeps inside it). It shows while the view that calls it is mounted. Escape, a click outside and the window going inactive call `OnClose`. With a `*ui.Signal[Layout]` (`Layout{Width, Height, Preview}`) it is resizable like JetBrains: drag an edge or corner (the dialog stays centered, so the dragged edge follows the pointer), from `SearchPopupMinWidth` x `SearchPopupMinHeight` up to the window minus `GapControl` on each side, on whole pixels. `Layout.X` and `Layout.Y` move it from the center, kept inside the window: pass the `Header` to `Grip(layout, header)` to drag the dialog by its empty header area, and a double click there centers it again. The caller saves the `Layout`; zero fields mean the defaults. `Header(left, right)` lays out tabs on the left and header actions on the right.
- `Tabs(label, selected, tabs)`: popup tabs; `selected` is a `*ui.Signal[int]`. `Query(label, query, QueryOptions{Placeholder, Toggles, Actions, Error, Busy, OnKeys}) ui.Element`: the input; `OnKeys` gets Up, Down, Page Up, Page Down, Tab, Shift+Tab, Cmd+Enter, Enter and changes, so the focus stays in the input.
- `Results(st, ResultsOptions{Label, Rows, Fill, Empty, OnSelect, OnAccept})` with `st := NewResultsState()` and `st.Clamp(rows)` where the rows change: rows of kind `RowItem` (a `list.Item` and key caps), `RowHeader` (a sticky section title) and `RowMore` (a muted "Show 12 more files" row). `ResultsState.Move` skips headers.
  `Fill` makes the list take the height that is left.
- `Preview(st func() *editor.State, PreviewOptions{Label, Title, Message, Busy, Layout, Results})`: a read-only code pane under the results with an optional path header (`Title`); it shrinks first when the window is short. With `Layout` and `Results` a splitter above it resizes it (`Layout.Preview`, whole pixels, at least `PaneMinHeight` for each side).

### design (root)

- `Root(settings func() Settings, view func())`: wrap each window's content in it once. It picks the palette from `Settings{Appearance, HighContrast, FollowHighContrast, SystemAccent}` and the system's appearance, accent and contrast. It sets the window theme and makes `view` again when the palette changes. `settings` must read signals.
- `Text(s, style)` (`s` is a string or a `func() string`), `Stack(gap, body)`, `Inline(gap, body)`, `Spacer()`, `ViewBody(body)`, `Page(title, body)`, `Form(label, body)`, `Setting(title, description, control)`, `SettingRow(title, description, SettingOptions{Category, Modified, Note, Menu}, control)` (`Modified` is a `func() bool`).
- `Gallery()`: every component in dark and light. `DESIGN_SHOTS=<dir> go test ./internal/design -run 'Gallery|QuickInput'` writes PNGs.

## Redlines and optical alignment

`internal/design/redline` reviews a screenshot the way a designer does with red lines. `redline.Analyze` takes the PNG, the accessibility boxes and the scale. It returns findings, an annotated PNG and a text report.

The annotated PNG shows:

- Red outlines on every box, and red gap dimensions between neighbours.
- Pink padding dimensions inside containers.
- Cyan guides on edges that 3 or more boxes share.
- Purple boxes on measured ink (icons and text cap bands), and yellow `#n` markers on findings.

| Rule | Flags | Threshold |
| --- | --- | --- |
| `align` | Edges or centres of related boxes that almost line up | 1 device px to 3 px |
| `gap` | A gap in a row or column of same-role boxes that differs from the others | 1 device px to 4 px off the median |
| `padding` | Container padding off the 4 px grid (a 1 px border is allowed) | Any |
| `optical` | Icon ink centre off the box centre, or a row icon off the row centre | More than 0.5 px, and more than 1 device px |
| `text-band` | Cap band (cap top to baseline) off the centre of a box with its own background | More than 0.5 px, and more than 1 device px |
| `crisp` | A fill or border edge on a part pixel that blurs | Edge off the device grid with a blended pixel |
| `icon-set` | Monochrome icons in one group with a different optical size or stroke weight | Size multiplied or divided by 1.5, stroke +/-0.5 px |
| `contrast` | Real-pixel contrast of text and icons against their background, also hovered, pressed and selected | 4.5:1 text, 3:1 icons |

Each finding in the report names the element (role, label, bounds), the area of the view it is in, the rule, the measured value, the expected value, a fix with a token, the likely component, an allow key and a crop PNG.

### Optical centering rules

- Text: never move text by a fraction of a pixel. The owner's displays are scale 1, where a half-pixel offset blurs every glyph. Correct optical centring with whole px only: `token.TextStyle.ApplyLine` lifts single-line `TextLabel` text by `token.TextRise` (1 px) inside the same box height, or change the box size so the difference to the line height is even.
- Text inside a fill (badges, keycaps, chips): build the fill as a `ui.Row` with `s.Align(s.Center)` and `s.Justify(s.Center)`, with the text as a child. Never set `s.Height` on a `ui.Text` to centre it. MyGo draws the text at the top of the box.
- Fills next to text (chips, keycaps): `token.TextStyle.WholeText` gives the text a whole-px width so that the next fill starts on a whole pixel.
- Bars: children of a bar with a top border use `s.Height(s.Fill)`, not the bar height token, so that they do not sit on a half pixel.

### Gates

Fix findings in `internal/design` with tokens. Do not use raw numbers. Check every UI change in dark and light:

- Components: `go test ./internal/design -run TestGalleryRedlines` renders the gallery headless at scale 1 and scale 2 in dark, light, dark high contrast and light high contrast. It also checks hover, pressed and keyboard focus for each control. Set `DESIGN_SHOTS=<dir>` to write `<view>.redline.png`, `<view>.redline.txt` and the crops. Set `DESIGN_REDLINE_DETAIL=1` to add every measurement to the report.
- Views: `EDITOR_E2E_ARTIFACTS=<dir> go test -tags e2e -run TestViewRedlines ./e2e/` opens each view of the demo project in dark and light. It also checks hover states. Each view writes `<view>-<state>-<theme>.png` and the redline files. The app captures at scale 1, so the optical threshold there is 1 px.

Both gates fail on any finding that is not in the allowlist. An allowlist entry is `<view prefix|*> <allow key prefix> -- <reason>`:

- Components: `internal/design/testdata/redline_allowlist.txt`
- Views: `e2e/testdata/redline_allowlist.txt`

Give each entry a reason that names the owner package and the px values. The allowlists only shrink. A stale entry fails the gate. `DESIGN_REDLINE_UPDATE=1` or `EDITOR_REDLINE_UPDATE=1` removes stale entries.

### Screenshot rule

Do not read screenshots to find problems. The text report has the numbers. Read at most one cropped image for each view, and only at the end, after all text checks pass. Read the per-finding crops only when a number is not enough to decide.

## Do and do not

| Do | Do not |
| --- | --- |
| `action.IconButton(icons.Refresh, "Refresh", action.IconOptions{Keys: "⌘R"})` | `ui.ButtonBase().Style(s.Width(22), s.Height(22), s.Background(t.SurfaceHover))` |
| `ui.Row().Style(s.Gap(token.GapInline.Px()))` in design code, `design.Inline(token.GapInline, ...)` in features | `ui.Row().Style(s.Gap(4))` |
| `s.Hover(s.Background(p.List.Hover))` in the style | Code that reads the hover state |
| `list.Item{Git: token.GitModified}` | `s.TextColor(s.Hex("#E2C08D"))` |
| `feedback.Empty(...)` with an action | A gray "Nothing here" text |
| `badge.Tag("bug", badge.TagOptions{Tone: token.ToneError})` | Custom pills with alpha math |
| `design.Text("Changes", token.TextTitle)` | `strings.ToUpper` and `s.FontSize(11)` |
| `c.SetMenuPresentation(ui.PopoverMenus)` for menus drawn in the theme | Mixed native and drawn menus in one view |

## Migration checklist

Replace each hand-coded pattern with the component, then shrink `internal/design/testdata/rules_allowlist.txt` with `DESIGN_RULES_UPDATE=1 go test ./internal/design -run TestDesignRules`. The allowlist only shrinks.

| Pattern | Replace with |
| --- | --- |
| `iconButton`, `pressable` (workspace/chrome.go, gitui/widgets.go, prui/issueui widgets) | `action.IconButton`, `action.MenuIconButton`, `action.CommandIconButton` |
| `textButton`, `ui.Button` | `action.Button`, `action.SplitButton` |
| `ui.TextInput`, `ui.TextArea`, search boxes with toggles | `field.TextInput`, `field.TextArea`, `field.SearchInput` with `field.Toggle` |
| `ui.Checkbox`, `ui.Switch`, `ui.Select` | `action.Checkbox`, `action.Switch`, `action.Select` |
| `sectionTitle`, sidebar section headers | `pane.Header`, `pane.Section`, `pane.Stack` |
| View title rows | `pane.ViewTitle` |
| `emptyState`, `loadingState`, `errorState` | `feedback.Empty`, `feedback.Loading`, `feedback.Error` |
| `badge`, count pills | `badge.Count`, `badge.Tag` |
| Palette rows and `palette.Highlight` | `quickinput.View`, `list.Spans` |
| File tree guides, twisties and selection override | `list.Tree` |
| Status bar items | `chrome.StatusItem` |
| Tab bar | `chrome.TabStrip` |
| Activity bar | `chrome.ActivityBar` |
| Title bar, command center, back and forward | `chrome.CommandCenter`, `chrome.NavButton`; `TitleBarHeight` goes from 52 to `token.TitleBarHeight` (35) |
| Breadcrumbs | `chrome.Breadcrumbs` |
| `c.Theme()` colors, `s.Palette`, `s.RGB`/`s.Hex` | `token.Of()` roles |
| Named numeric constants (`rowHeight = 30`, `panelRadius = 10`) | Semantic tokens; delete the constants |

Files with violations today (count in parentheses):

- internal/app: welcome.go (17)
- internal/workspace: activitybar.go (23), filetree/view.go (21), tabbar.go (20), status.go (18), toolwindows.go (17), watermark.go (15), titlebar.go (14), sidebar.go (13), breadcrumbs.go (12), github.go (9), chrome.go (7), editorgroup.go (7), prompt.go (6), insights.go (3), viewers.go (3), brackets.go (1), view.go (1)
- internal/gitui: commitview.go (42), widgets.go (38), branches.go (31), logview.go (29), push.go (19), worktrees.go (19), merge.go (17), conflicts.go (16), patchtab.go (16), statusbar.go (16), logdetails.go (15), stash.go (14), diffview.go (12), rebase.go (12), changes.go (11), remotes.go (11), submodules.go (11), linechange.go (10), shelf.go (10), namedialogs.go (9)
- internal/prui: detailview.go (95), diff.go (43), create.go (36), widgets.go (34), sideview.go (33), dialog.go (23), stateview.go (14), notifications.go (12), status.go (7), logs.go (5)
- internal/issueui: detailview.go (57), widgets.go (36), side.go (20), create.go (19), stateview.go (14), working.go (7), format.go (3)
- internal/viewer: chrome.go (29), hex.go (16), media.go (16), image.go (10), pdf.go (5), markdown.go (1)
- internal/history: page.go (33)
- internal/insights: list.go (28)
- internal/palette: palette.go (23)
- internal/prefs: keys.go (34), settings.go (30), common.go (7)
- internal/largefile: findbar.go (9), view.go (6)

## Known gaps

- MyGo has no keyboard-only focus state on list rows, so row actions show on any focus of the list, not only keyboard focus.
- The tester cannot force hover, so the gallery shows hover through tests rather than screenshots.
- A long-press history menu uses a hidden anchor with `PopoverMenuButtonOptions.Open`; MyGo has no long-press menu on a button.
- Native menus ignore the palette; use popover menus for themed menus.

## Owner decisions (2026-11-26)

| Topic | Decision |
|---|---|
| Appearance | Follow the system, with a setting to force Light or Dark (`workbench.colorTheme`: System, Light, Dark). |
| Accent | The macOS system accent color. |
| Surfaces | Opaque theme colors for the title bar, sidebar, panel and status bar. No vibrancy. |
| Density | VS Code default: 22 px rows, 35 px tabs, 22 px status bar, 13 px UI text. |
| Editor font | OpenMono Nerd 16 px (`editor.fontFamily`, `editor.fontSize`), bundled from anomalyco/openmono v1.001 with its SIL OFL 1.1 license and the Nerd Fonts icon licenses. The commit input (`scm.inputFontSize`) and the Markdown preview (`markdown.preview.fontSize`) also use 16 px. UI text stays 13 px. |
| Tabs | Xcode-like: rounded, borderless tabs with a soft fill for the active tab. |
| Status bar | Neutral. Color only for warnings and conflicts. |
| Title bar | 36 px. The command center shows the project name. The window title is "file - project". |
| Motion | None. Everything is instant (owner, 2026-11-26: "everything should just be snappy"). |
| Panel | Bottom by default. A command moves it to the right and remembers it. |
| Icons | Hugeicons 1.5 px stroke at 16 px. The selected view icon uses the filled variant. |
| Problems and TODO | Bottom panel tabs, with counts in the status bar. |
| Preview tabs | On for single clicks. |
| Open Editors | Shown in the Explorer, collapsed by default. |
| Empty editor group | App logo and the shortcut list. |
| Minimap | Off. |
