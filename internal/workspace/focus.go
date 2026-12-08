package workspace

import (
	"slices"

	"github.com/egoist/mygo/ui"
)

type part int

const (
	partNone part = iota
	partSide
	partEditor
	partPanel
)

type focusFlags struct {
	side, panel bool
	sideIn      *ui.Signal[bool]
	want        *ui.Signal[part]
}

func (w *Workspace) parts() []part {
	var out []part
	if !w.sidebarHidden.Peek() {
		out = append(out, partSide)
	}
	out = append(out, partEditor)
	if w.panelOpen() && len(w.tools.panels) > 0 {
		out = append(out, partPanel)
	}
	return out
}

func (w *Workspace) currentPart() part {
	switch {
	case w.focus.side:
		return partSide
	case w.focus.panel:
		return partPanel
	}
	return partEditor
}

func (w *Workspace) FocusNextPart() {
	w.cyclePart(1)
}

func (w *Workspace) FocusPreviousPart() {
	w.cyclePart(-1)
}

func (w *Workspace) cyclePart(delta int) {
	ps := w.parts()
	i := max(slices.Index(ps, w.currentPart()), 0)
	w.focusPart(ps[(i+delta+len(ps))%len(ps)])
}

func (w *Workspace) focusPart(p part) {
	switch {
	case p == partEditor:
		w.focusTab.Set(w.active.ActiveTab())
	case p == partSide && focusView(findView(w.tools.sideViews, w.tools.side.Peek())):
	case p == partPanel && focusView(findView(w.tools.panels, w.tools.panel.Peek())):
	default:
		w.focus.want.Set(p)
	}
}

func focusView(v *toolView) bool {
	return v != nil && v.focus != nil && v.focus()
}

func (w *Workspace) focusExplorerTree() bool {
	w.tree.Focus()
	return true
}

func (w *Workspace) FocusSideBar() {
	w.FocusSideView(w.tools.side.Peek())
}

func (w *Workspace) FocusSideView(id string) {
	w.ShowSideView(id)
	w.focusPart(partSide)
}

func (w *Workspace) takeFocus(p part, el ui.Element) {
	c := ui.Current()
	ui.Watch(w.focus.want.Get, func(want, _ part) {
		if want != p {
			return
		}
		w.focus.want.Set(partNone)
		c.Post(func() { el.Focus() })
	})
}

func (w *Workspace) trackFocus(el ui.Element, flag *bool, within *ui.Signal[bool]) {
	set := func(in bool) {
		*flag = in
		if within != nil {
			within.Set(in)
		}
	}
	ui.Watch(el.FocusWithin, func(in, _ bool) { set(in) })
	ui.OnCleanup(func() { set(false) })
}
