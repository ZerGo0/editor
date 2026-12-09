package chrome

import "github.com/egoist/mygo/ui"

type tabList struct {
	selected *ui.Signal[int]
	reveals  bool
	tabs     []ui.Element
	shown    int
}

func newTabList(selected *ui.Signal[int], reveals bool) *tabList {
	return &tabList{selected: selected, reveals: reveals, shown: noTab}
}

func (l *tabList) host(count func() int, onSelect func(i int), list func(el ui.Element), tab func(el ui.Element, i int)) ui.Element {
	host := ui.Row().TabStop(false).OnFocus(func(on bool) {
		if on {
			l.focusSelected()
		}
	})
	host.Children(func() {
		ui.DynamicOn(count, func(n int) { l.mount(n, onSelect, list, tab) })
	})
	return host
}

func (l *tabList) mount(n int, onSelect func(i int), list func(el ui.Element), tab func(el ui.Element, i int)) {
	parts := ui.TabsBase(l.selected)
	list(parts.List)
	if onSelect != nil {
		parts.List.OnChange(func() { onSelect(l.selected.Peek()) })
	}
	tabs := make([]ui.Element, n)
	l.tabs = tabs
	parts.List.Children(func() {
		for i := range tabs {
			tabs[i] = parts.Tab()
			tab(tabs[i], i)
		}
	})
	if l.reveals {
		l.reveal(tabs)
	}
}

func (l *tabList) reveal(tabs []ui.Element) {
	ui.Watch(l.selected.Get, func(i, _ int) {
		if i == l.shown || i < 0 || i >= len(tabs) {
			return
		}
		l.shown = i
		tabs[i].ScrollIntoView(ui.ScrollIntoViewOptions{})
	})
}

func (l *tabList) focusSelected() {
	if i := l.selected.Peek(); i >= 0 && i < len(l.tabs) {
		l.tabs[i].Focus()
	}
}

func itemAt[T any](items *ui.Memo[[]T], i int) T {
	if all := items.Get(); i < len(all) {
		return all[i]
	}
	var zero T
	return zero
}
