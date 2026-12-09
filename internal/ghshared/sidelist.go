package ghshared

import (
	"slices"

	"github.com/ZerGo0/editor/internal/design/field"
	"github.com/ZerGo0/editor/internal/design/list"
	"github.com/ZerGo0/editor/internal/design/token"
	"github.com/egoist/mygo/style"
	"github.com/egoist/mygo/ui"
)

func SelectedRow[R any](rows func() []R, key func(R) string, selected *ui.Signal[string]) (R, bool) {
	want := selected.Peek()
	all := ui.Untrack(rows)
	at := slices.IndexFunc(all, func(r R) bool { return key(r) == want })
	if at < 0 {
		var none R
		return none, false
	}
	return all[at], true
}

func SideList[R any](rows func() []R, key func(R) string, o list.ViewOptions[R, string], item func(R) list.Item, activate func(R), headerOpen func(R) *ui.Signal[bool]) *ui.ListElement[R, string] {
	l := list.View(rows, key, o, item)
	l.OnKey(func(k ui.KeyEvent) bool {
		r, ok := SelectedRow(rows, key, o.Select)
		switch {
		case !ok:
			return false
		case k.Mods == 0 && k.Key == ui.KeyEnter:
			activate(r)
			return true
		}
		open := headerOpen(r)
		return open != nil && ToggleSectionWithArrows(open, k)
	})
	return l
}

func SideSearch(label, placeholder string, text *ui.Signal[string], searching func() bool, run func(string)) {
	ui.Column().Style(style.Width(style.Fill), style.Padding(token.GapInline.Px(), token.PadRow.Px(), token.GapControl.Px(), token.PadRow.Px()), style.NoShrink(true)).Children(func() {
		field.SearchInput(label, text, field.SearchOptions{Placeholder: placeholder, ID: "search"}).OnSubmit(func() { run(text.Peek()) })
	})
	ui.Watch(text.Get, func(now, prev string) {
		if now == "" && prev != "" && searching() {
			run("")
		}
	})
}
