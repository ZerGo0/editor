package palette

import (
	"strings"

	"github.com/ZerGo0/editor/internal/design/focus"
	"github.com/ZerGo0/editor/internal/design/quickinput"
	"github.com/ZerGo0/editor/internal/fuzzy"
	"github.com/egoist/mygo/ui"
)

type Action struct {
	Icon  *ui.SVG
	Label string
	Run   func()
}

type Item struct {
	ID        string
	Label     string
	Detail    string
	Keys      string
	Positions []int
	Value     any
	Icon      *ui.SVG
	Leading   func()
	Action    *Action
	Group     string
	Disabled  bool
}

type Mode struct {
	Label       string
	Placeholder string
	Empty       string
	Selected    int
	Search      func(query string, done func([]Item))
	Accept      func(Item)
	AcceptAlt   func(Item)
	Dismiss     func()
}

type Palette struct {
	WindowKeys focus.Keys
	mode       *ui.Signal[*Mode]
	state      *quickinput.State
	items      *ui.Signal[[]Item]
	searched   string
	seq        int
}

func New() *Palette {
	return &Palette{mode: ui.NewSignal[*Mode](nil), state: quickinput.NewState(), items: ui.NewSignalFunc[[]Item](nil, nil)}
}

func Static(items []Item) func(string, func([]Item)) {
	return func(query string, done func([]Item)) { done(Filter(items, query)) }
}

func Filter(items []Item, query string) []Item {
	rs := fuzzy.Filter(query, len(items), func(i int) string { return items[i].Label })
	out := make([]Item, len(rs))
	for i, r := range rs {
		out[i] = items[r.Index]
		out[i].Positions = r.Match.Positions
	}
	return out
}

func (p *Palette) Show(m Mode) {
	p.Close()
	p.mode.Set(&m)
	p.state.Reset("")
	p.refresh()
	if m.Selected > 0 && m.Selected < len(p.items.Peek()) {
		p.state.Selected.Set(m.Selected)
	}
}

func (p *Palette) IsOpen() bool {
	return p.mode.Get() != nil
}

func (p *Palette) Label() string {
	if m := p.mode.Get(); m != nil {
		return m.Label
	}
	return ""
}

func (p *Palette) Query() string {
	return p.state.Query.Get()
}

func (p *Palette) Close() {
	m := p.mode.Peek()
	p.reset()
	if m != nil && m.Dismiss != nil {
		m.Dismiss()
	}
}

func (p *Palette) reset() {
	p.mode.Set(nil)
	p.items.Set(nil)
	p.seq++
}

func (p *Palette) Move(delta int) {
	if p.mode.Peek() != nil {
		p.state.Move(delta, len(p.items.Peek()))
	}
}

func (p *Palette) Accept() {
	if p.mode.Peek() == nil {
		return
	}
	p.acceptAt(p.state.Selected.Peek(), false)
}

func (p *Palette) acceptAt(i int, alt bool) {
	if items := p.items.Peek(); i >= 0 && i < len(items) {
		p.accept(items[i], alt)
	}
}

func (p *Palette) accept(it Item, alt bool) {
	m := p.mode.Peek()
	if it.Disabled {
		return
	}
	p.reset()
	switch {
	case m == nil:
	case alt && m.AcceptAlt != nil:
		m.AcceptAlt(it)
	case m.Accept != nil:
		m.Accept(it)
	}
}

func (p *Palette) runAction(i int) {
	if items := p.items.Peek(); i >= 0 && i < len(items) {
		if a := items[i].Action; a != nil && a.Run != nil {
			a.Run()
		}
	}
	p.refresh()
}

func (p *Palette) refresh() {
	p.searched = p.state.Query.Peek()
	p.seq++
	m := p.mode.Peek()
	if m == nil || m.Search == nil {
		p.items.Set(nil)
		return
	}
	seq := p.seq
	query := strings.TrimLeft(p.searched, " ")
	m.Search(query, func(items []Item) {
		if seq == p.seq && p.mode.Peek() != nil {
			p.items.Set(items)
		}
	})
}

func (p *Palette) View() {
	ui.DynamicOn(p.mode.Get, func(m *Mode) {
		if m == nil {
			return
		}
		ui.Watch(p.state.Query.Get, func(query, _ string) {
			if query != p.searched {
				p.refresh()
			}
		})
		quickinput.View(m.Label, p.state, p.quickItems, quickinput.Options{
			Placeholder: m.Placeholder,
			Empty:       func() string { return m.Empty },
			WindowKeys:  p.WindowKeys,
			OnAccept:    p.acceptAt,
			OnAction:    p.runAction,
			OnClose:     p.Close,
		})
	})
}

func (p *Palette) quickItems() []quickinput.Item {
	src := p.items.Get()
	items := make([]quickinput.Item, len(src))
	for i, it := range src {
		items[i] = quickinput.Item{Label: it.Label, Matches: it.Positions, Description: it.Detail, Icon: it.Icon, Leading: it.Leading, Keys: it.Keys}
		items[i].Group = it.Group
		if it.Action != nil {
			items[i].Action = &quickinput.Action{Icon: it.Action.Icon, Label: it.Action.Label}
		}
	}
	return items
}
