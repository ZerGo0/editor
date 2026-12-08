package workspace

import (
	"context"
	"slices"

	"github.com/ZerGo0/editor/internal/layout"
	"github.com/ZerGo0/editor/internal/workspace/symbolnav"
	"github.com/egoist/mygo/ui"
)

type peekState struct {
	view   *symbolnav.Peek
	tab    *layout.Tab
	line   int
	cancel context.CancelFunc
	gen    int
	anchor *ui.Signal[symbolnav.Anchor]
}

func (w *Workspace) initPeek() {
	w.peek.anchor = ui.NewSignal(symbolnav.Anchor{})
	w.peek.view = symbolnav.New(symbolnav.Env{
		Host:  w,
		Open:  w.openLocation,
		Focus: func() { w.focusTab.Set(w.peek.tab) },

		WindowKeys: w.modalKeys(),
	})
}

func (w *Workspace) peekView() {
	pk := &w.peek
	loop := ui.OnFrame(func(ui.Frame) bool {
		w.trackPeek()
		return pk.view.Visible()
	})
	ui.Watch(pk.view.Visible, func(visible, _ bool) {
		if visible {
			w.trackPeek()
			loop.Start()
		}
	})
	pk.view.View(pk.anchor.Get)
}

func (w *Workspace) trackPeek() {
	pk := &w.peek
	if !pk.view.Visible() {
		return
	}
	t := pk.tab
	if t == nil || t.Editor == nil || !w.isShown(t) {
		pk.view.Close()
		pk.anchor.Set(symbolnav.Anchor{})
		return
	}
	el, ok := w.editorElement(t)
	if !ok {
		pk.anchor.Set(symbolnav.Anchor{})
		return
	}
	st := t.Editor
	line := min(pk.line, st.Buffer.LineCount()-1)
	area := el.Bounds()
	shift := area.Y - float32(st.ScrollY())
	pk.anchor.Set(symbolnav.Anchor{Area: area, Top: shift + float32(st.LineTop(line)), Bottom: shift + float32(st.LineTop(line+1))})
}

func (w *Workspace) isShown(t *layout.Tab) bool {
	return slices.ContainsFunc(w.layout.Groups(), func(g *layout.Group) bool { return g.ActiveTab() == t })
}

func (w *Workspace) referenceSearchVisible() bool {
	return w.peek.view.Visible()
}
