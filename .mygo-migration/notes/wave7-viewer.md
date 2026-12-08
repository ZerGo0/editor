# wave7: internal/viewer, internal/viewer/hexdump

hexdump uses no MyGo. It has no change.

## Exported API changes (viewer)

- `(*State).View(c *ui.Context) ui.Element` -> `View() ui.Element`. Same for `(*Preview).View` and `(*Compare).View`. Callers drop `c` and chain `.Style(...)`/`.Key(...)` on the result.
- `(*State).Handle() *ui.Handle` -> `Focus()` and `FocusWithin() bool`. Same for `(*Preview)`. `Focus()` called before the view mounts is kept and applied (AutoFocus) when the focusable element mounts. Workspace `focusContent`: replace `h.Focus()`/`h.FocusWithin()` on the handle with these methods.
- `NewPreview(h, path, text func() string, opts)` keeps its signature, but `text` is now followed with `ui.Watch`: it must read a signal (for example the editor buffer version) so that edits reach the preview. The first value shows at once; later values are debounced 250 ms (same as before).
- Workspace `endViewerFrame` (pause media when the viewer did not draw this frame) is not necessary now: the media pane pauses itself with `ui.OnCleanup` when its view unmounts. `State.Pause()` still exists.

## Patterns to copy

- Per-pane state in signals; body is `ui.DynamicOn(phase, ...)` over loading / shown / failed / empty.
- Focus target: `el.Ref(&s.focus)` plus a `wantFocus` flag consumed with `AutoFocus()` (state.go `focusable`).
- A button whose icon/label changes (Play/Pause): `DynamicOn(key{playing, focused})`, read `ui.Untrack(button.Focused)` and `AutoFocus()` the new one so focus stays (chrome.go `playButton`).
- Canvas: `Draw` reads with `Peek`; one `ui.Effect` reads the signals and calls `el.Repaint()`. View size: `ui.Watch(el.Size().Get, set)`.
- Zoomed picture in a clip box: `style.Position(Absolute)` with `Left/Top` bindings to center it, `style.X/Y` for the pan. Do not rely on Justify(Center) for an overflowing child (it starts at the top).
- Timers: `c.After(d, fn)` and keep the cancel func; cancel it in `ui.OnCleanup` and in Close.
- Text measured for Draw: `ui.ShapeText(text, attr, width)` once, keep the layout in a closure.
- Tests: `Tester.Find` gives the unclipped rect; use `AccessByRole(...).Bounds` (H = 0 off screen) for "is it visible". Children of a `RoleImage` element are not in the access tree.

## Behavior not kept

- The media "not drawn for a while" watchdog is gone; unmount cleanup replaces it. A view that stays mounted but hidden (not unmounted) keeps playing.
- Markdown anchor links call `markdown.ViewElement.ScrollToAnchor` (`AnchorVersion` is gone in 1.0).
- Edit menu Copy / Select All reach the hex view as Cmd+C / Cmd+A keys through the engine (`InputCommand` handling removed).
- The image view posts `bitmap.ReleasePixels` once after the first paint, so it asks for one more frame before it goes idle (test does one extra `Frame()`).

## Open items

- Callers (workspace, gitui, multidiff) must migrate to the API above.
