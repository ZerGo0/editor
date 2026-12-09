package chrome

import (
	"github.com/ZerGo0/editor/internal/design/action"
	s "github.com/egoist/mygo/style"
	"github.com/egoist/mygo/ui"
)

func NavButton(icon *ui.SVG, command string, history func(m *ui.Menu)) ui.Element {
	wrap := ui.Box().Key("nav:" + command).Style(s.NoShrink(true))
	wrap.Children(func() {
		b := action.CommandIconButton(icon, command)
		if history == nil {
			return
		}
		open := ui.NewSignal(false)
		b.ContextMenu(history).OnLongPress(func() { open.Set(true) })
		action.PopoverMenu(menuAnchor("history-anchor"), history, ui.PopoverMenuButtonOptions{Open: open})
	})
	return wrap
}
