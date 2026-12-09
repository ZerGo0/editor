package finder

import (
	"github.com/ZerGo0/editor/internal/design/token"
	"github.com/egoist/mygo/ui"
)

func (d *Dialog) watchBusy() {
	c := ui.Current()
	stop := func() {}
	ui.Watch(d.busy, func(busy, _ bool) {
		stop()
		stop = func() {}
		if !busy {
			d.showBusy.Set(false)
			return
		}
		stop = c.After(token.SpinnerDelay, func() { d.showBusy.Set(true) })
	})
	ui.OnCleanup(func() { stop() })
}
