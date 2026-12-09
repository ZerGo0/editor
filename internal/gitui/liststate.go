package gitui

import "github.com/egoist/mygo/ui"

type listState[T any] struct {
	open     *ui.Signal[bool]
	loading  *ui.Signal[bool]
	err      *ui.Signal[error]
	items    *ui.Signal[[]T]
	selected *ui.Signal[int]
	gen      int
}

type listRow[T any] struct {
	Index int
	Item  T
}

func listRowKey[T any](r listRow[T]) int { return r.Index }

func (s listState[T]) emptyOr(busy func() bool) func() bool {
	return func() bool { return len(s.items.Get()) == 0 || busy() }
}

func newListState[T any](open bool) listState[T] {
	return listState[T]{
		open:     ui.NewSignal(open),
		loading:  ui.NewSignal(false),
		err:      ui.NewSignalFunc[error](nil, nil),
		items:    ui.NewSignalFunc[[]T](nil, nil),
		selected: ui.NewSignal(noRow),
	}
}

func openList[T any]() listState[T] { return newListState[T](true) }

func (s *listState[T]) reopen() {
	s.gen++
	s.items.Set(nil)
	s.err.Set(nil)
	s.loading.Set(false)
	s.selected.Set(noRow)
	s.open.Set(true)
}

func (s *listState[T]) begin() int {
	s.gen++
	s.loading.Set(true)
	s.err.Set(nil)
	return s.gen
}

func (s *listState[T]) apply(gen int, items []T, err error) bool {
	if gen != s.gen {
		return false
	}
	s.loading.Set(false)
	s.err.Set(err)
	s.items.Set(items)
	return true
}

func (s *listState[T]) rows() []listRow[T] {
	items := s.items.Get()
	rows := make([]listRow[T], len(items))
	for i, it := range items {
		rows[i] = listRow[T]{Index: i, Item: it}
	}
	return rows
}

func (s *listState[T]) current() (T, bool) {
	items, i := s.items.Peek(), s.selected.Peek()
	if i < 0 || i >= len(items) {
		var zero T
		return zero, false
	}
	return items[i], true
}

func (s *listState[T]) hasSelection() bool {
	i := s.selected.Get()
	return i >= 0 && i < len(s.items.Get())
}

func (s *listState[T]) clampSelection() {
	n, i := len(s.items.Peek()), s.selected.Peek()
	if i >= n || (i < 0 && n > 0) {
		s.selected.Set(min(max(i, 0), n-1))
	}
}
