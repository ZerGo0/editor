package action

import (
	"github.com/ZerGo0/editor/internal/design/token"
	s "github.com/egoist/mygo/style"
	"github.com/egoist/mygo/ui"
)

var menuBelowEnd = ui.Placement{Align: s.End, Offset: token.Space4.Px()}

func PopoverMenu(anchor ui.Element, menu func(m *ui.Menu), o ui.PopoverMenuButtonOptions) ui.Element {
	if o.Open == nil {
		o.Open = ui.NewSignal(false)
	}
	closeWhenInactive(o.Open)
	return anchor.KeepFocus().PopoverMenuButton(menu, o)
}

func closeWhenInactive(open *ui.Signal[bool]) {
	active := ui.Current().WindowActive()
	ui.Watch(active.Get, func(on, _ bool) {
		if !on {
			open.Set(false)
		}
	})
}
