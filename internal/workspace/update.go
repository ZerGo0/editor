package workspace

import (
	"sync"

	"github.com/egoist/mygo"
	"github.com/egoist/mygo/ui"
)

type updateQueue struct {
	mu      sync.Mutex
	win     *mygo.Window
	ctx     *ui.Context
	pending []func()
}

func (w *Workspace) update(fn func()) {
	run := fn
	fn = w.guarded(func() {
		run()
		w.layoutChanged()
	})
	q := &w.updates
	q.mu.Lock()
	win, ctx := q.win, q.ctx
	if win == nil {
		q.pending = append(q.pending, fn)
	}
	q.mu.Unlock()
	switch {
	case win != nil:
		win.Update(fn)
	case ctx != nil:
		ctx.Post(w.runPendingUpdates)
	}
}

func (w *Workspace) updateQuietly(fn func() (visible bool)) {
	q := &w.updates
	q.mu.Lock()
	win := q.win
	q.mu.Unlock()
	if win == nil {
		w.update(func() { fn() })
		return
	}
	mygo.RunOnMain(w.guarded(func() {
		if fn() {
			w.layoutChanged()
		}
	}))
}

func (w *Workspace) attachUpdates(win *mygo.Window) {
	q := &w.updates
	q.mu.Lock()
	q.win = win
	pending := q.pending
	q.pending = nil
	q.mu.Unlock()
	for _, fn := range pending {
		win.Update(fn)
	}
}

func (w *Workspace) windowContext() *ui.Context {
	q := &w.updates
	q.mu.Lock()
	defer q.mu.Unlock()
	return q.ctx
}

func (w *Workspace) attachContext(c *ui.Context) {
	q := &w.updates
	q.mu.Lock()
	q.ctx = c
	headless := q.win == nil
	q.mu.Unlock()
	if headless {
		c.Post(w.runPendingUpdates)
	}
}

func (w *Workspace) runPendingUpdates() {
	q := &w.updates
	q.mu.Lock()
	pending := q.pending
	q.pending = nil
	q.mu.Unlock()
	for _, fn := range pending {
		fn()
	}
}
