package workspace

import (
	"github.com/ZerGo0/editor/internal/design/pane"
	"github.com/ZerGo0/editor/internal/design/token"
	"github.com/ZerGo0/editor/internal/layout"
	"github.com/egoist/mygo/ui"
)

const (
	resizeSidebarLabel = "Resize Primary Side Bar"
	resizePanelLabel   = "Resize Panel"
	resizeGroupsLabel  = "Resize Editor Groups"
	ViewSizeStep       = 60
	fullPercent        = 100
)

type sashStates struct {
	sidebar     pane.SplitState
	panelBottom pane.SplitState
	panelRight  pane.SplitState
	groups      map[*layout.Node]*pane.SplitState
	percent     map[*layout.Node]*ui.Signal[float32]
}

func (st *sashStates) reset() {
	st.groups = map[*layout.Node]*pane.SplitState{}
	st.percent = map[*layout.Node]*ui.Signal[float32]{}
}

func (w *Workspace) sidebarSplit() ui.Element {
	return pane.Split(&w.sashes.sidebar, w.sidebarWidth, pane.SplitOptions{
		Label: resizeSidebarLabel, FirstMin: token.SidebarMinWidth, SecondMin: token.EditorMinWidth,
		Reset: defaultSidebarWidth, Snap: pane.SnapFirst, Hidden: w.sidebarHidden,
	}, func() { w.sidebar() }, func() { w.main() })
}

func (w *Workspace) panelSplit(right bool, editors func()) ui.Element {
	o := pane.SplitOptions{Label: resizePanelLabel, Percent: true, Snap: pane.SnapSecond, Hidden: w.tools.panelHidden}
	state, size := &w.sashes.panelBottom, w.tools.panelPercent
	if right {
		state, size = &w.sashes.panelRight, w.tools.sidePercent
		o.FirstMin, o.SecondMin, o.Reset = token.EditorMinWidth, token.PanelMinWidth, defaultSidePanel
	} else {
		o.Vertical, o.FirstMin, o.SecondMin, o.Reset = true, token.EditorMinHeight, token.PanelMinHeight, defaultPanelPercent
	}
	return pane.Split(state, size, o, editors, func() { w.panelView(right) })
}

func (w *Workspace) groupSash(n *layout.Node) *pane.SplitState {
	if w.sashes.groups == nil {
		w.sashes.reset()
	}
	st, ok := w.sashes.groups[n]
	if !ok {
		st = &pane.SplitState{}
		w.sashes.groups[n] = st
	}
	return st
}

func (w *Workspace) nodePercent(n *layout.Node) float32 {
	if sig, ok := w.sashes.percent[n]; ok {
		return sig.Peek()
	}
	return n.Percent
}

func (w *Workspace) setNodePercent(n *layout.Node, v float32) {
	n.Percent = v
	if sig, ok := w.sashes.percent[n]; ok {
		sig.Set(v)
	}
}

func (w *Workspace) syncSashes() {
	for n, sig := range w.sashes.percent {
		sig.Set(n.Percent)
	}
}

func (w *Workspace) nodeSplit(n *layout.Node, first, second func()) ui.Element {
	o := pane.SplitOptions{Label: resizeGroupsLabel, Vertical: n.Vertical, Percent: true, Divider: true, Reset: halfPercent,
		FirstMin: token.EditorMinWidth, SecondMin: token.EditorMinWidth}
	if n.Vertical {
		o.FirstMin, o.SecondMin = token.EditorMinHeight, token.EditorMinHeight
	}
	size := ui.NewSignal(n.Percent)
	if w.sashes.percent == nil {
		w.sashes.reset()
	}
	w.sashes.percent[n] = size
	ui.Watch(size.Get, func(v, _ float32) { n.Percent = v })
	return pane.Split(w.groupSash(n), size, o, first, second)
}

func (w *Workspace) EvenEditorWidths() {
	w.layout.Even()
	w.groupsExpanded = false
	w.syncSashes()
}

func (w *Workspace) ToggleEditorWidths() {
	if w.groupsExpanded {
		w.EvenEditorWidths()
		return
	}
	w.layout.Expand(w.active)
	w.groupsExpanded = true
	w.syncSashes()
}

func (w *Workspace) ResizeView(delta float32, width, height bool) {
	switch {
	case w.focus.side && !w.sidebarHidden.Peek() && width:
		w.resizeSidebar(delta)
	case w.focus.panel && w.panelOpen():
		w.resizePanel(delta, width, height)
	default:
		w.resizeGroup(delta, width, height)
	}
}

func (w *Workspace) resizeSidebar(delta float32) {
	hi := w.sidebarWidth.Peek() + delta
	if total := w.sashes.sidebar.Total(); total > 0 {
		hi = min(hi, total-token.EditorMinWidth.Px())
	}
	w.sidebarWidth.Set(max(hi, token.SidebarMinWidth.Px()))
}

func (w *Workspace) resizePanel(delta float32, width, height bool) {
	t := &w.tools
	switch {
	case t.panelRight.Peek() && width:
		t.sidePercent.Set(shiftPercent(t.sidePercent.Peek(), -delta, w.sashes.panelRight.Total()))
	case !t.panelRight.Peek() && height:
		t.panelPercent.Set(shiftPercent(t.panelPercent.Peek(), -delta, w.sashes.panelBottom.Total()))
	}
}

func (w *Workspace) resizeGroup(delta float32, width, height bool) {
	steps := w.layout.Path(w.active)
	for i := len(steps) - 1; i >= 0; i-- {
		s := steps[i]
		if s.Node.Vertical && !height || !s.Node.Vertical && !width {
			continue
		}
		d := delta
		if !s.First {
			d = -delta
		}
		w.setNodePercent(s.Node, shiftPercent(w.nodePercent(s.Node), d, w.groupSash(s.Node).Total()))
		w.groupsExpanded = false
		return
	}
}

func shiftPercent(p, delta, total float32) float32 {
	if total <= 0 {
		return p
	}
	return min(max(p+delta*fullPercent/total, 0), fullPercent)
}
