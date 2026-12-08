# Wave 5: internal/design/chrome

Package done: internal/design/chrome. `go vet -gcflags=-e` clean, `go test` passes (13 tests, 4 new), gofmt clean, `go tool mygo vet` clean, no `TODO(mygo 1.0)`.

## Exported API changes (old -> new)
All functions lost the `c *ui.Context` argument; option callbacks lost theirs (`Tab.Leading`, `Crumb.Leading`, `TabStripOptions.Actions`: `func()`).

### TabStrip (caller: internal/workspace/tabbar.go, internal/design/gallery.go)
- `TabStrip(c, selected *int, tabs []Tab, o)` -> `TabStrip(selected *ui.Signal[int], tabs func() []Tab, o)`.
  `tabs` is read in a memo: give a func that reads the signals the tabs come from (group tabs, doc modified, preview, pinned, deleted...).
  The tab list remounts only when the count changes; each tab's label, tooltip, color and content follow `tabs()` in place.
  Static slice: `func() []chrome.Tab { return items }` (gallery).
- `selected` must be a signal the caller keeps in sync with `g.Active` (e.g. `ui.Watch` from the group, or make Active a signal). `OnSelect(i)` runs on user choice only (click, arrows, "Show Opened Editors" menu).
- `TabStripOptions.Drop`: `func(at int, target ui.Element) DropMark` (per frame) -> `func(at int, target ui.Element) func() DropMark`.
  Called once when a tab mounts (and for the empty area after the tabs, `at = len(tabs)`, remounted when the count changes).
  Attach `target.OnDragOver[T]` / `OnDragMove[T]` / `OnDrop[T]` there and return a reader of the mark (a signal set from OnDragMove, reset to DropNone on `over == false` / drop). The strip shows the accent line while it is not DropNone.
  workspace/editordrop.go `tabStripDrop` (read `ui.DragOver`/`ui.Drop`/`copyHeld(c)` per frame) must become those handlers; `copyHeld` -> `ui.Current().Modifiers()` in the handler.
- `DropSide(target)` -> `DropSide(target ui.Element, at ui.Point) DropMark`; `at` is the window point that OnDragMove/OnDrop give.
- Middle click (`OnAuxClick`), double click (`OnDoubleClick`, `OnEmptyDoubleClick`), `Menu`, `EmptyMenu`, `Drag` (now `DragFrom`, nil drags nothing), `OnClose`, `OnUnpin`: same signatures.

### ActivityBar (caller: internal/workspace/activitybar.go, gallery.go)
- `ActivityBar(c, label, selected *int, items []Activity) ui.Element` -> `ActivityBar(label, selected *ui.Signal[int], items func() []Activity, onSelect func(i int)) ui.Element`.
- `bar.Changed()` -> `onSelect` (user choice only). The returned element is a host row around the tab list: style it (`.Style(s.Shrink(1), s.MinWidth(0))`); `bar.Focus()` (takeFocus) moves the focus to the chosen tab.
- `items` compares with `slices.Equal` (Activity is comparable), so a func that rebuilds an equal slice changes nothing.

### ViewTabs (caller: internal/workspace/toolwindows.go)
- `ViewTabs(c, label, selected *int, tabs []ViewTab)` -> `ViewTabs(label, selected *ui.Signal[int], tabs func() []ViewTab, onSelect func(i int)) ui.Element`.
  `viewTabs.Changed()` -> `onSelect`. Same host row and focus forwarding as ActivityBar. The chosen tab scrolls into view when the selection changes.

### Breadcrumbs (caller: internal/workspace/breadcrumbs.go)
- `Breadcrumbs(c, label, crumbs)` -> `Breadcrumbs(label, crumbs)`. Crumbs are plain values read once: remount on path/symbol change (`ui.DynamicOn` keyed on the path and symbol).
- `Crumb.Focus bool` -> `*ui.Signal[bool]`: set it to true to focus the crumb; the crumb sets it back to false (replaces `w.crumbs.want`).
- `Crumb.Open *bool` -> `*ui.Signal[bool]` (PopoverMenuButtonOptions.Open).
- `.Shortcut(0, ui.KeyEscape)` on the result -> `.OnShortcut(0, ui.KeyEscape, fn)`.

### Status, command center, nav
- `StatusItem(text, o)`, `StatusParts(label, parts, o)`: only the context went. Values are read once: callers whose text/icon/tone change (position, problems, git sync, blame...) wrap the item in `ui.DynamicOn` keyed on a comparable value. With `Command`, disabled follows `action.Lookup`.
- `CommandCenter(text, command, pathMenu)`; `CommandCenterBounds(c)` -> `CommandCenterBounds()` (uses `ui.Current()`; returns the live bounds of this window's command center; call it in a handler, binding or effect). Callers: quickinput.go:69, quickinput_test.go:83, workspace/titlebar_test.go:28.
- `NavButton(icon, command, history)`: only the context went (built on `action.CommandIconButton`; long press opens the history, touch only, as in 0.10).

## Patterns
- tablist.go: `ui.TabsBase` numbers tabs by call order and never forgets them, so a tab list that can grow or shrink is remade with `ui.DynamicOn(count, ...)` and each tab reads its item by index from a memo. Per-tab content: `ui.Dynamic` reading the item, building in `ui.Untrack` (Tab has a func field, so no DynamicOn key).
- Show-on-hover inside a tab: `tab.Group()` + two absolute layers in the end slot (`s.GroupHover(s.Invisible(true))` / `s.Invisible(true), s.GroupHover(s.Invisible(false))`); an invisible close button takes no pointer, focus or accessibility node.
- Horizontal wheel scroll: `OnScroll` + `ScrollState.ScrollTo`, with the offset kept in a local updated by `ui.Watch(scroll.X, ...)` so several wheel events in one frame add up.
- Per-window registry: key a map by `ui.Current().Root()` (comparable, one per window), delete it in `ui.OnCleanup`.
- Tests: buttons inside a tab are not in the access tree (tab is a leaf): use `tt.Find`/`tt.Click` for them. A double click in a test needs a first `ClickAt` on the same element, else MyGo counts it as 1.

## Behavior not kept / changed
- ActivityBar: the tab's accessible description was the badge text alone; now it is the tooltip (label, keys and badge text). MyGo 1.0 joins the tooltip and Description, so an explicit badge Description repeated the badge.
- When the number of tabs changes, the tab list is remade: a tab that had the keyboard focus loses it.
- ViewTabs: focusing the returned element now focuses the chosen tab (0.10 focused the row).

## Open
- None in scope. TestDesignRules (internal/design) not run: the design root package does not compile yet.
