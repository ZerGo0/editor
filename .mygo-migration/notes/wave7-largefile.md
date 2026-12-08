# Wave 7: internal/largefile, internal/document

Packages done: internal/largefile, internal/document. Each: `go vet -gcflags=-e` clean, `go test` passes (largefile also with -race -count=2), gofmt clean, `go tool mygo vet <dir>` clean, no `TODO(mygo 1.0)`.
internal/document needed no code change (no UI; editor.Buffer API it uses is unchanged in 1.0).

## Exported API changes (old -> new)

### largefile
- `View(c, s *State) ui.Element` -> `View(s *State) ui.Element`. Call it ONCE per mount (it binds itself to the state). Caller internal/workspace/editorgroup.go:79:
  `largefile.View(e.large).Style(s.Grow(1), s.Width(s.Fill))`; key the mount per tab with `ui.DynamicOn`/`ui.For` instead of `c.Key(tab.ID)`.
- `(*State).Handle() *ui.Handle` -> removed. New `(*State).Focus()`: focuses the text area; called before the view mounts, it focuses it at mount (as the 0.10 handle did).
  workspace focusContent(g, tab, e.large.Handle()): call `e.large.Focus()` where it called `h.Focus()`; for "focus within" keep the element View returns (`.Ref(&el)`) and read `el.FocusWithin()` in a binding/Watch.
- `State` stays a struct literal: `&largefile.State{Doc: d, Find: sh}`. `Find` must be a `findwidget.NewShared()` (or nil). Exported fields `Doc`, `Caret`, `Anchor`, `Top` unchanged (plain values; the view does not follow outside writes to them until the next input).

## Patterns
- Self-drawn widget: one plain model + a revision signal. Every handler changes the model, then calls `changed()` (re-lays out the visible lines and bumps the signal). An `ui.Effect` reading the signal and `el.Focused()` calls `el.Repaint()`; the status bar is `ui.DynamicOn` on a comparable struct read after the signal.
- Input: `el.TextClient(tc)` (InsertText/Compose/EndComposition/TextInputState with the caret in window coords from `el.Bounds()`, plus `Command(name, run)` for the Edit menu) + `OnKey` + `OnPointer` (press captures until release) + `OnScroll` (DX/DY same sign as 0.10 InputScroll).
- `ui.ShapeText`'s layout type is not exported: keep closures (`caret`, `index`, `paint`) in the cache entry instead of the layout. Layout offsets are runes now (display.units count runes, not UTF-16).
- Element size: `ui.Watch(el.Size().Get, ...)` (skip the zero size before the first layout) in place of comparing the Draw rect each paint.
- Doc index progress / search goroutines: `c.Post(...)` with the `c` taken at mount; `ui.OnCleanup` unhooks `OnIndexProgress`.
- Find bar: `ui.Show(open, findBar)`, field AutoFocus at mount, `Focus()` on the kept field when Find runs again while open; Escape via `in.OnKey`; Match Case change re-searches through `ui.Watch` (first apply skipped).

## Behavior changed / not kept
- Find step keys (shared Steps, e.g. F3) work while the focus is inside the large-file view (OnKey on the view column). 0.10 used a window-wide `c.Shortcut`, so they also fired with the focus elsewhere in the window while the bar was open.
- An IME composition is dropped when the view loses the focus (MyGo EndComposition); 0.10 left it shown.
- Input methods get only the caret box (no surrounding text), as in 0.10.

## Open
- TestDesignRules (internal/design) FAILS on internal/largefile/view.go: `style.FontSize(fontSize)` (raw-number). 0.10 passed the size in a `ui.Font{Size: 13}` literal, which the rule did not see. Fix in internal/design/token (owner of tokens): add a token for this editor font (e.g. `LargeFileFontSize = Size{13}` or a mono `TextStyle` with size 13) and use it in `textFont` in view.go. I did not add `//design:allow` (the value is not dictated by an outside format) and did not switch to `token.TextMono` (12 pt Menlo: a visible change).
