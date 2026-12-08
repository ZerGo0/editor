# Wave 1 (main agent)
- token.TextStyle: `Apply(el) ui.Element` kept (now `el.Style(t.Attr())`); new `Attr() s.Attr` returns the text bundle (FontSize, FontWeight, FixedLineHeight, Font for mono).
- token.Elevation: `Apply(el, p)` kept; new `Attr(p) s.Attr` (the shadow).
- token.TextStyle.wholeWidth uses `ui.ShapeText`.
- layout.Tab.Handle removed (it was unused).
- telemetry.FrameClock: `BuildStarted()` renamed `FrameStarted()` (call it from a `ui.OnFrame` loop / frame start, not a view build); `Input(ev)` now stamps time.Now(); scroll is no longer an InputEvent kind.
- keymap: `ui.InputEvent.PhysicalKey` -> `Physical`. keymap.StrokeFor still takes ui.InputEvent (from `el.ObserveInput`).
- token.Of() now reads the theme with ui.Untrack (no untracked-read report); view tests may assert tt.Untracked() is empty again.
