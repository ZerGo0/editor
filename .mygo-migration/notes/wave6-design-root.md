# Wave 6: internal/design (root), redline, testdata, docs/design.md

Done: internal/design (root Go files and tests), internal/design/redline (two fix texts only), docs/design.md. testdata unchanged.
`go vet -gcflags=-e` clean, gofmt clean, `go tool mygo vet internal/design` clean, no `TODO(mygo 1.0)` in scope.
`go test ./internal/design/...`: all pass except one TestGalleryRedlines finding (see Open). TestDesignRules and TestNoMotion pass today.

## Exported API changes (old -> new)
- `Apply(s Settings) *token.Palette` -> removed. New `Root(settings func() Settings, view func())`.
  Wrap each window's content once: `design.Root(func() design.Settings { ...read signals... }, w.content)`.
  A memo picks the palette from the settings and `c.Preferences()` (accent, high contrast). For `AppearanceSystem` it calls
  `c.SetThemes(light, dark)` (both palettes' themes), so MyGo follows the system appearance; the memo reads `c.Theme().Dark` to know it.
  For Dark/Light it calls `c.SetTheme`. It calls `c.DisableAnimations()` after each theme change (ends theme cross-fades).
  `view` is made again (`ui.DynamicOn` on the palette) when the palette changes, so components read `token.Of()` once.
  `settings` must read signals (settings store values as signals), else the theme never follows a setting change.
  - internal/workspace/view.go: `ApplyTheme(s) *token.Palette` -> a `func() design.Settings` (same mapping, reading signals).
    The window view becomes `design.Root(themeSettings, func() { p := token.Of(); ...root background p.Layer.Editor, w.codeTheme = p.CodeTheme(), content... })`.
    Anything that must not remount on a theme change (model state, signals) must live outside `view`.
  - e2e/qa_measure_test.go: drop the `design.Apply` call; `ui.ShapeText` needs no theme.
  - `Settings`, `Appearance`, `AppearanceSystem/Dark/Light` unchanged.
- `Text(s string, style)` -> `Text[V string | func() string](v V, style)`; pass a func for text that changes (viewer clock and zoom label).
  The result is `ui.Element`: `.SingleLine().Shrink(1)` chains -> `.Style(s.SingleLine(true), s.Shrink(1), s.MinWidth(0))`.
- `SettingOptions.Modified`: `bool` -> `func() bool` (nil = not modified). prefs/settings.go: a func reading the setting signals.
  `Category`, `Note`, `Menu` unchanged (Note is read once). Hover/focus background and the gear reveal are style states now.
- `Stack`, `Inline`, `Spacer`, `ViewBody`, `Page`, `Form`, `Setting`, `SettingRow`, `Gallery`: only the context argument went.

## Rules tests (how to check at the end)
- TestDesignRules now resolves the file's imports of `github.com/egoist/mygo/ui` and `.../style` (any alias: s, style, mygostyle).
  color-literal: `style.RGB/RGBA/Hex/Oklch/P3` calls and `style.Color{}` literals. theme-access: `.Theme()` calls and `style.Palette`.
  raw-widget: ui.Button, ButtonBase, TextInput(Base), TextArea(Base), Checkbox(Base), Switch(Base), Select, SelectBase, SelectBaseOpen,
  Segmented(Base), Tabs(Base), Toggle(Base), ProgressBar, Spinner, MenuButton, PopoverMenuButton. raw-number: same name-based check, with the
  1.0 attribute names added (PaddingX/Y/Top/..., MarginX/..., GapX/GapY, FixedLineHeight, InsetStart/End); `s.Percent(n)` arguments are
  not raw numbers (0.10's `MaxWidthPercent(halfPercent)` was not checked either; workspace/titlebar.go uses `s.MaxWidth(s.Percent(halfPercent))`).
- TestNoMotion flags ui.Animate, ui.NewAnimated, ui.NewAnimatedColor, ui.Spring, ui.Keyframes, ui.NewTimeline, `ui.Transition{}`,
  `ui.ContentTransition{}`, `ui.Animation{}`, `ui.SpringOptions{}`, ui.Smooth/Snappy/Bouncy, style.Enter/Exit, `.ContentTransition(`, `.ChildExit(`.
- Today both pass with the empty allowlist (feature packages, partly migrated, have no violation). After all waves, run
  `go test ./internal/design -run 'TestDesignRules|TestNoMotion'`. Fix new violations in the feature; do not regenerate the allowlist
  (it is empty and only shrinks).

## Patterns
- Window theme: `design.Root` (above). Gallery columns stay `ui.Themed(p.Theme())`; `token.Of()` inside reads the scoped theme.
- Show on row hover or focus: row `.Group()`, child `s.Of(s.Opacity(hidden), s.GroupHover(s.Opacity(full)), s.GroupFocusWithin(s.Opacity(full)))`.
- Scroll a row into view when the focus enters it: `ui.Watch(row.FocusWithin, func(in, was bool) { if in && !was { row.ScrollIntoView(ui.ScrollIntoViewOptions{}) } })`.
- Static list fixtures: `T = int` index rows (`rowIndexes(n)`, key identity) when items are not unique by label.

## Behavior not kept / changed
- None found in tests. The gallery state is signals made once per column (0.10 `ui.Local`).

## Open
- TestGalleryRedlines light@1x pointer-6 fails: pressing the picker row "Go Back" now selects it (MyGo 1.0 ui.List selects on press; 0.10
  selected on click release, after the sweep's CancelPress). On the light PickSelection (#005FB8) the key caps "⌃-" measure 4.47:1 < 4.5:1.
  The same contrast shows whenever that row is selected (keyboard too), so it is a real token gap, not a test artifact. Fix in
  internal/design/token `enforceContrast` (add `Over(p.Key.Background, p.List.PickSelection)` to the key-cap surfaces) or in
  picker/badge.Keys (selected-row key cap colors). Not in my scope; I did not add an allowlist entry.
- docs/design.md "Files with violations today" list was already stale at HEAD (the allowlist is empty); left as is.
