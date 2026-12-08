package list

import (
	"github.com/ZerGo0/editor/internal/design/token"
	s "github.com/egoist/mygo/style"
	"github.com/egoist/mygo/ui"
)

type Items[T any] interface {
	[]T | func() []T | *ui.Signal[[]T] | *ui.Memo[[]T]
}

type ViewOptions[T any, K comparable] struct {
	Label      string
	RowLabel   func(T) string
	Empty      func()
	Tree       bool
	Guides     bool
	Height     float32
	Select     *ui.Signal[K]
	SelectMany *ui.Set[K]
	Expanded   *ui.Set[K]
}

var (
	viewShape    = s.Of(s.Width(s.Fill), s.Background(s.Transparent))
	growShape    = s.Of(s.Grow(1), s.MinHeight(0))
	treeRowShape = s.Of(s.Padding(0), s.Gap(0))
)

func (o ViewOptions[T, K]) frame(el ui.Element, empty func() bool) {
	size := growShape
	if o.Height > 0 {
		size = s.Of(s.Height(o.Height), s.NoShrink(true))
	}
	el.Style(size, viewShape).Label(o.Label)
	if o.Empty != nil {
		el.Children(func() { ui.Show(empty, o.Empty) })
	}
}

func (o ViewOptions[T, K]) selection() *ui.Signal[K] {
	if o.Select == nil && o.SelectMany != nil {
		var zero K
		return ui.NewSignal(zero)
	}
	return o.Select
}

func (o ViewOptions[T, K]) rowLabel(item func(T) Item) func(T) string {
	if o.RowLabel != nil {
		return o.RowLabel
	}
	return func(t T) string { return AccessName(item(t)) }
}

func View[T any, K comparable, V Items[T]](items V, key func(T) K, o ViewOptions[T, K], item func(T) Item) *ui.ListElement[T, K] {
	width := ui.NewSignal[float32](0)
	var l *ui.ListElement[T, K]
	focused := func() bool { return l.FocusWithin() }
	l = ui.List(items, key, func(t T, r ui.ListRow) {
		it := item(t)
		row := Row(State{Row: r, Focused: focused, Width: width.Get, Depth: it.Depth, Branch: it.Branch, Open: it.Open, Guides: o.Guides, flat: o.Tree}, it)
		if o.Tree {
			flatTreeItem(row, it)
		}
	})
	l.RowHeight(token.RowHeight.Px()).OnWidth(width.Set)
	l.RowLabel(o.rowLabel(item))
	o.frame(l.Element, emptiness[T](items))
	sel := o.selection()
	if sel != nil {
		l.Select(sel)
	}
	if o.SelectMany != nil {
		l.SelectMany(o.SelectMany)
	}
	l.SelectionColor(s.Transparent)
	read := reader[T](items)
	pageKeys(l, func() []K { return keysOf(read(), key) }, sel, o.SelectMany)
	return l
}

func flatTreeItem(row ui.Element, it Item) {
	row.Role(ui.RoleTreeItem).Level(it.Depth + 1).Label(AccessName(it))
	if it.Branch {
		row.Expanded(it.Open)
	}
}

func Tree[T any, K comparable, V Items[T]](roots V, key func(T) K, children func(T) []T, o ViewOptions[T, K], item func(T) Item) *ui.TreeElement[T, K] {
	width := ui.NewSignal[float32](0)
	hovered := ui.NewSignal(false)
	var t *ui.TreeElement[T, K]
	focused := func() bool { return t.FocusWithin() }
	guides := func() bool { return hovered.Get() || focused() }
	open := o.Expanded
	if open == nil {
		open = ui.NewSet[K]()
	}
	t = ui.Tree(roots, key, children, func(v T, r ui.TreeRow) {
		Row(State{Row: r.ListRow, Focused: focused, Width: width.Get, Depth: r.Depth(), Branch: r.HasChildren(), Guides: true, shown: guides, tree: &r}, item(v))
	}).Prefix(func(ui.TreeRow) {}).Expanded(open)
	t.RowHeight(token.RowHeight.Px()).OnWidth(width.Set)
	t.OnHover(hovered.Set)
	t.RowLabel(o.rowLabel(item))
	o.frame(t.Element, emptiness[T](roots))
	sel := o.selection()
	if sel != nil {
		t.Select(sel)
	}
	if o.SelectMany != nil {
		t.SelectMany(o.SelectMany)
	}
	t.SelectionColor(s.Transparent)
	t.RowStyle(treeRowShape)
	read := reader[T](roots)
	pageKeys(t, func() []K { return shownKeys(read(), key, children, open) }, sel, o.SelectMany)
	return t
}

func reader[T any, V Items[T]](v V) func() []T {
	switch x := any(v).(type) {
	case func() []T:
		return func() []T { return ui.Untrack(x) }
	case *ui.Signal[[]T]:
		return x.Peek
	case *ui.Memo[[]T]:
		return x.Peek
	}
	items, _ := any(v).([]T)
	return func() []T { return items }
}

func emptiness[T any, V Items[T]](v V) func() bool {
	switch x := any(v).(type) {
	case func() []T:
		return func() bool { return len(x()) == 0 }
	case *ui.Signal[[]T]:
		return func() bool { return len(x.Get()) == 0 }
	case *ui.Memo[[]T]:
		return func() bool { return len(x.Get()) == 0 }
	}
	items, _ := any(v).([]T)
	return func() bool { return len(items) == 0 }
}

func keysOf[T any, K comparable](items []T, key func(T) K) []K {
	out := make([]K, len(items))
	for i, it := range items {
		out[i] = key(it)
	}
	return out
}

func shownKeys[T any, K comparable](roots []T, key func(T) K, children func(T) []T, open *ui.Set[K]) []K {
	var out []K
	var walk func(items []T)
	walk = func(items []T) {
		for _, it := range items {
			k := key(it)
			out = append(out, k)
			if kids := children(it); kids != nil && open.PeekHas(k) {
				walk(kids)
			}
		}
	}
	walk(roots)
	return out
}
