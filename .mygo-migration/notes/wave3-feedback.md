# Wave 3: internal/design/feedback

Done: internal/design/feedback. go vet -gcflags=-e clean, go test passes (12 tests), gofmt clean, go tool mygo vet clean, no TODO(mygo 1.0).

## Exported API changes (old -> new)
All functions lost the `c *ui.Context` argument.
- `HoverCard(c, anchor, body) ui.Element` -> `HoverCard[V ui.StringValue](anchor, text V, body func())` (no return). `text` is required and non-empty: MyGo 1.0 shows a tip only for an anchor with a description; it also becomes the anchor's accessible description. Caller: internal/gitui/scmgraph.go:255 (pass e.g. the commit subject).
- `ToastHost(c, o) ui.Element` -> `ToastHost(o)` (no return). `ToastHostOptions.Focus`: `*bool` -> `*ui.Signal[bool]`. Set it to true to focus the newest toast's action (else secondary, else close button); the host sets it back to false. Caller: internal/workspace/notify.go (`toastState.focus` becomes a signal; FocusToasts does `focus.Set(...)`).
- `Toast(c, o) string` -> `Toast(o) string` (reads ui.Current(); call it in a view, handler or effect). When `o.ID` is empty it makes an ID itself ("feedback-toast-N"). Busy/secondary data is kept in a package map keyed by window and ID (`Toast.Data` is gone in 1.0) and dropped in OnClose.
- `Progress(c, label string, value float64)` -> `Progress[L ui.StringValue, V ui.FloatValue](label L, value V)`: pass a func/signal to follow a changing value or label. `ProgressBar(label)` and `Spinner(label)`: only the context argument went.
- `Task(c, label string, o)` -> `Task[L ui.StringValue](label L, o)`. `TaskOptions.Value`: `float64` -> `func() float64`; nil means Indeterminate. Static: `func() float64 { return v }`. Callers: internal/gitui/scm.go:134 (also drop c.Key(t); key the rows with ui.For), internal/design/gallery_parts.go:166.
- `Skeleton`, `CodeSkeleton`, `DiffSkeleton`, `SkeletonEditor`, `LoadingPane`, `Empty`, `Error`, `Notice`: only the context argument went. They return ui.Element; callers chain `.Style(s.Grow(1))` etc. in place of `.Grow(1)`.
- `CodeSkeleton`/`DiffSkeleton` call `configure` once, as the view runs once (0.10 called it every frame).

## Patterns
- Delay before showing (SpinnerDelay): `pastDelay()` in loading.go returns a `*ui.Signal[bool]` set by `c.After`, cancelled with ui.OnCleanup. Use it with `ui.Show` or `s.Invisible(func() bool { return !shown.Get() })`.
- Hover card beside an anchor with tooltip timing: TooltipBase with an empty tip plus `ui.AttachTo(anchor, ui.Placement{Side: ui.SideRight, Align: s.Start, ...})` inside the tip function (TECHDEBT in hovercard.go).
- Custom toasts: `ui.ToastViewportBase(viewport, toast)`; the viewport column is placed with `s.Position(s.Absolute)`, `s.Right`, `s.Bottom` (a fill viewport would pause toast timers on any hover).
- Tests: `tt.Find(title)` can return a toast root (its Label is the title); use `tt.AccessByRole(ui.RoleText, title)` for the text.

## Behavior not kept / notes
- HoverCard's z-index token (LayerTooltip) and the toast viewport's LayerToast are not used: MyGo layers stack by themselves. `token.LayerToast`, `token.LayerTooltip` and `(*token.Palette).Fill(hovered, pressed)` now have no callers outside token (possible dead code, token's owner decides).
- Toast buttons other than close have no tooltip, as in 0.10.

## Open
- None in scope. internal/design TestDesignRules could not run: other design packages (list, pane, ...) do not compile yet.
