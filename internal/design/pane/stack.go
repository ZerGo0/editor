package pane

import (
	"maps"
	"math"

	"github.com/ZerGo0/editor/internal/design/token"
	s "github.com/egoist/mygo/style"
	"github.com/egoist/mygo/ui"
)

const defaultWeight float32 = 1

type Pane struct {
	ID          string
	Title       string
	Count       func() int
	Actions     func()
	ShowActions bool
	Busy        func() bool
	Body        func()
}

type StackState struct {
	Collapsed *ui.Signal[map[string]bool]
	Weights   *ui.Signal[map[string]float32]
}

func NewStackState() StackState {
	return StackState{
		Collapsed: ui.NewSignalFunc(map[string]bool{}, maps.Equal[map[string]bool]),
		Weights:   ui.NewSignalFunc(map[string]float32{}, maps.Equal[map[string]float32]),
	}
}

type stacker struct {
	st      *StackState
	panes   []Pane
	room    ui.Reader[ui.Size]
	heights map[string]ui.Reader[ui.Size]
}

type sashDrag struct {
	above, below, moved float32
	on                  bool
}

var paneColumn = s.Of(s.Width(s.Fill), s.MinHeight(0), s.Shrink(0))

func Stack(st *StackState, panes []Pane) ui.Element {
	stack := ui.Column().Key("pane-stack").Style(s.Width(s.Fill), s.Height(s.Fill), s.MinHeight(0))
	k := &stacker{st: st, panes: panes, room: stack.Size(), heights: map[string]ui.Reader[ui.Size]{}}
	stack.Children(func() {
		cols := make([]ui.Element, len(panes))
		for i, pn := range panes {
			open := func() bool { return !k.st.Collapsed.Get()[pn.ID] }
			cols[i] = ui.Column().Key(pn.ID).Style(paneColumn).Children(func() {
				ui.DynamicOn(func() string { return k.above(i) }, func(above string) {
					if above != "" {
						k.sash(above, pn.ID)
					}
				})
				o := SectionOptions{Count: pn.Count, Actions: pn.Actions, ShowActions: pn.ShowActions, Busy: pn.Busy, Border: i > 0}
				header(pn.Title, open, func() { k.toggle(pn.ID) }, o)
				if pn.Body != nil {
					ui.Show(open, func() { ui.Column().Key("body").Style(sectionBody).Children(pn.Body) })
				}
			})
			k.heights[pn.ID] = cols[i].Size()
		}
		for i, pn := range panes {
			cols[i].Style(s.Dynamic(func() s.Attr { return k.paneStyle(pn.ID) }))
		}
	})
	return stack
}

func (k *stacker) toggle(id string) {
	collapsed := maps.Clone(k.st.Collapsed.Peek())
	if collapsed == nil {
		collapsed = map[string]bool{}
	}
	collapsed[id] = !collapsed[id]
	k.st.Collapsed.Set(collapsed)
}

func (k *stacker) above(i int) string {
	collapsed := k.st.Collapsed.Get()
	if collapsed[k.panes[i].ID] {
		return ""
	}
	for j := i - 1; j >= 0; j-- {
		if id := k.panes[j].ID; !collapsed[id] {
			return id
		}
	}
	return ""
}

func (k *stacker) height(id string) float32 {
	if h, ok := k.heights[id]; ok {
		return h.Get().Height
	}
	return 0
}

func (k *stacker) paneStyle(id string) s.Attr {
	if k.st.Collapsed.Get()[id] {
		return s.Attr{}
	}
	size := k.openSizes()[id]
	return s.Of(s.Grow(size.grow), s.Basis(size.basis), s.Shrink(1), s.MinHeight(token.PaneMinHeight.Px()))
}

type paneSize struct {
	basis float32
	grow  float32
}

func (k *stacker) openSizes() map[string]paneSize {
	collapsed := k.st.Collapsed.Get()
	sizes := map[string]paneSize{}
	var open []string
	var weights, used float32
	for _, pn := range k.panes {
		if collapsed[pn.ID] {
			used += k.height(pn.ID)
			continue
		}
		open = append(open, pn.ID)
		weights += k.weight(pn.ID)
	}
	free := float32(math.Floor(float64(k.room.Get().Height - used)))
	if len(open) == 0 || free <= 0 {
		for _, id := range open {
			sizes[id] = paneSize{grow: k.weight(id)}
		}
		return sizes
	}
	for i, id := range open {
		if i == len(open)-1 {
			sizes[id] = paneSize{basis: free, grow: 1}
			break
		}
		h := float32(math.Floor(float64(free * k.weight(id) / weights)))
		sizes[id] = paneSize{basis: h}
		free -= h
		weights -= k.weight(id)
	}
	return sizes
}

func (k *stacker) weight(id string) float32 {
	if w, ok := k.st.Weights.Get()[id]; ok && w > 0 {
		return w
	}
	return defaultWeight
}

func (k *stacker) sash(above, below string) {
	var drag sashDrag
	resize := func(r SashResult) {
		switch {
		case r.Reset:
			k.st.Weights.Set(map[string]float32{})
			return
		case r.Held && !drag.on:
			drag = sashDrag{above: k.height(above), below: k.height(below), on: true}
		case !r.Held:
			drag.on = false
		}
		switch {
		case r.Delta == 0:
		case drag.on:
			drag.moved += r.Delta
			k.resize(above, below, drag.above, drag.below, drag.moved)
		default:
			k.resize(above, below, k.height(above), k.height(below), r.Delta)
		}
	}
	sashAnchor(true, func() float32 { return token.SashSize.Px() / 2 }).Key("sash").Children(func() {
		Sash(SashOptions{Label: "Resize " + titleOf(k.panes, above), Rows: true, OnResize: resize}).
			Style(s.Top(0), s.Left(0), s.Right(0), s.Bottom(0))
	})
}

func titleOf(panes []Pane, id string) string {
	for _, pn := range panes {
		if pn.ID == id {
			return pn.Title
		}
	}
	return id
}

func (k *stacker) resize(above, below string, a, b, dy float32) {
	collapsed := k.st.Collapsed.Peek()
	weights := maps.Clone(k.st.Weights.Peek())
	if weights == nil {
		weights = map[string]float32{}
	}
	for _, pn := range k.panes {
		if h := k.height(pn.ID); !collapsed[pn.ID] && h > 0 {
			weights[pn.ID] = h
		}
	}
	if a > 0 && b > 0 {
		dy = max(dy, token.PaneMinHeight.Px()-a)
		dy = min(dy, b-token.PaneMinHeight.Px())
		weights[above], weights[below] = a+dy, b-dy
	}
	k.st.Weights.Set(weights)
}
