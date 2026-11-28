package list

import (
	"github.com/egoist/mygo/ui"
)

type ViewOptions struct {
	Label    string
	RowLabel func(i int) string
	Empty    func(c *ui.Context)
	Tree     bool
	Guides   bool
	Height   float32
}

func (o ViewOptions) size(el ui.Element) ui.Element {
	if o.Height > 0 {
		return el.Height(o.Height).Shrink(0)
	}
	return el.Grow(1).MinHeight(0)
}

func View(c *ui.Context, s *ui.ListState, n int, o ViewOptions, item func(i int) Item) ui.Element {
	l := o.size(ui.List(c, s, n)).FillWidth().Label(o.Label).Background(ui.Transparent)
	width := ObserveWidth(c, l)
	s.Label = o.RowLabel
	if s.Label == nil {
		s.Label = func(i int) string { return AccessName(item(i)) }
	}
	l.Rows(func(r ui.ListRow) {
		it := item(r.Index)
		Row(r.Context, State{Selected: r.Selected(), Focused: r.ListFocused(), Hovered: r.Hovered(), Depth: it.Depth, Branch: it.Branch, Open: it.Open, Width: width, Guides: o.Guides, flat: o.Tree}, it)
	})
	pageKeys(c, s, n, func(row int) {
		var key any = row
		if s.Key != nil {
			key = s.Key(row)
		}
		_ = selectOnly[string](s.Selection, key) || selectOnly[int](s.Selection, key)
	})
	if n == 0 && o.Empty != nil {
		l.Children(func() { o.Empty(c) })
	}
	return l
}

func Tree[K comparable](c *ui.Context, s *ui.OutlineState[K], roots []K, children func(K) []K, o ViewOptions, item func(K) Item) ui.Element {
	box := o.size(ui.Column(c)).FillWidth()
	guides := box.Hovered()
	width := ObserveWidth(c, box)
	focused := s.List.FocusWithin(c)
	selected := selection(s)
	var outline ui.Element
	box.Children(func() {
		var cur ui.OutlineRow
		s.Prefix = func(r ui.OutlineRow) { cur = r }
		outline = ui.Outline(c, s, roots, children, func(k K) {
			st := State{Selected: selected(k), Focused: focused, Depth: cur.Depth, Branch: cur.Branch, Open: cur.Open,
				Guides: guides || focused, Width: width, arrow: cur.Arrow, tree: true}
			Row(c, st, item(k))
		}).Grow(1).FillWidth().MinHeight(0).Label(o.Label).Background(ui.Transparent)
		pageKeys(c, &s.List, s.Rows(), func(row int) { selectOnly[K](s.List.Selection, s.Item(row)) })
		if len(roots) == 0 && o.Empty != nil {
			outline.Children(func() { o.Empty(c) })
		}
	})
	return outline
}

func selection[K comparable](s *ui.OutlineState[K]) func(K) bool {
	if many, ok := s.List.Selection.(*ui.Selection[K]); ok && many != nil {
		return many.Has
	}
	if s.List.Selected == nil {
		return func(K) bool { return false }
	}
	row := *s.List.Selected
	if row < 0 || row >= s.Rows() {
		return func(K) bool { return false }
	}
	chosen := s.Item(row)
	return func(k K) bool { return k == chosen }
}
