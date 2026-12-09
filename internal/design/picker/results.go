package picker

import (
	"strconv"

	"github.com/ZerGo0/editor/internal/design/badge"
	"github.com/ZerGo0/editor/internal/design/list"
	"github.com/ZerGo0/editor/internal/design/token"
	s "github.com/egoist/mygo/style"
	"github.com/egoist/mygo/ui"
)

const (
	none        = -1
	noResults   = "No results"
	oneResult   = "1 result"
	manyResults = " results"
)

type RowKind uint8

const (
	RowItem RowKind = iota
	RowHeader
	RowMore
)

type Row struct {
	Kind   RowKind
	Item   list.Item
	Title  string
	Keys   string
	Hidden int
}

type ResultsState struct {
	Selected *ui.Signal[int]
	rows     *ui.Signal[[]Row]
	list     *ui.ListElement[entry, int]
}

type ResultsOptions struct {
	Label string
	Rows  int
	Fill  bool
	Empty func()
	Input func() ui.Element
	Busy  func() bool

	OnSelect func(i int)
	OnAccept func(i int)
}

type entry struct {
	index        int
	row          Row
	place, count int
}

var (
	resultsShape = s.Of(s.Width(s.Fill), s.Background(s.Transparent))
	fillShape    = s.Of(s.Grow(1), s.Basis(0), s.Shrink(1), s.MinHeight(token.PaneMinHeight.Px()))
	statusShape  = s.Of(s.Position(s.Absolute), s.Width(token.Space0.Px()), s.Height(token.Space0.Px()))
	headerRow    = s.Of(s.Height(token.RowHeight.Px()), s.Width(s.Fill), s.Padding(0, token.PadRow.Px()), s.Align(s.Center))
)

func NewResultsState() *ResultsState {
	return &ResultsState{Selected: ui.NewSignal(none), rows: ui.NewSignalFunc[[]Row](nil, nil)}
}

func (st *ResultsState) selectable(i int) bool {
	rows := st.rows.Peek()
	return i >= 0 && i < len(rows) && rows[i].Kind != RowHeader
}

func (st *ResultsState) SelectFirst(rows []Row) {
	st.Selected.Set(none)
	st.Clamp(rows)
}

func (st *ResultsState) Reset(rows []Row) {
	st.SelectFirst(rows)
	if st.list != nil {
		st.list.ScrollTo(0, s.Start)
	}
}

func (st *ResultsState) Clamp(rows []Row) {
	st.rows.Set(rows)
	st.clamp()
}

func (st *ResultsState) clamp() {
	if st.selectable(st.Selected.Peek()) {
		return
	}
	for i := range st.rows.Peek() {
		if st.selectable(i) {
			st.Selected.Set(i)
			return
		}
	}
	st.Selected.Set(none)
}

func (st *ResultsState) Move(delta int) {
	n := len(st.rows.Peek())
	at := st.Selected.Peek()
	if n == 0 || at == none {
		return
	}
	step := 1
	if delta < 0 {
		step = -1
	}
	for range max(delta*step, 1) {
		for next := 1; next <= n; next++ {
			if i := (at + step*next%n + n) % n; st.selectable(i) {
				at = i
				break
			}
		}
	}
	st.Selected.Set(at)
	if st.list != nil {
		st.list.ScrollTo(at, 0)
	}
}

func (st *ResultsState) Current() (Row, bool) {
	i := st.Selected.Peek()
	if !st.selectable(i) {
		return Row{}, false
	}
	return st.rows.Peek()[i], true
}

func (st *ResultsState) height() float32 {
	if st.list == nil {
		return 0
	}
	return st.list.LayoutBounds().H
}

func Results(st *ResultsState, o ResultsOptions) {
	p := token.Of()
	ui.Watch(func() bool {
		st.rows.Get()
		return st.selectable(st.Selected.Get())
	}, func(ok, _ bool) {
		if !ok {
			st.clamp()
		}
	})
	size := fillShape
	if !o.Fill {
		n := o.Rows
		if n <= 0 {
			n = token.SearchPopupRows
		}
		size = s.Of(s.Height(token.RowHeight.Px()*float32(n)), s.NoShrink(true))
	}
	l := ui.List(func() []entry { return entries(st.rows.Get()) }, func(e entry) int { return e.index }, func(e entry, r ui.ListRow) {
		resultRow(st, p, e, r, o)
	})
	l.Select(st.Selected).Header(func(e entry) bool { return e.row.Kind == RowHeader }).
		RowLabel(func(e entry) string { return rowLabel(e.row) }).
		RowHeight(token.RowHeight.Px()).SelectionColor(s.Transparent).KeepFocus().
		Label(o.Label).Style(resultsShape, size)
	if o.Empty != nil {
		l.Children(func() { ui.Show(func() bool { return len(st.rows.Get()) == 0 }, o.Empty) })
	}
	st.list = l
	ui.OnCleanup(func() {
		if st.list == l {
			st.list = nil
		}
	})
	status := ui.NewSignal("")
	ui.Watch(func() int {
		if o.Busy != nil && o.Busy() {
			return none
		}
		return items(st.rows.Get())
	}, func(n, _ int) {
		if n != none {
			status.Set(resultCount(n))
		}
	})
	ui.Box().Style(statusShape).Role(ui.RoleStatus).Label(status)
}

func resultRow(st *ResultsState, p *token.Palette, e entry, r ui.ListRow, o ResultsOptions) {
	if e.row.Kind == RowHeader {
		r.Element().Role(ui.RoleHeading).Label(e.row.Title)
		header(p, e.row)
		return
	}
	it := e.row.Item
	if e.row.Kind == RowMore {
		title := e.row.Title
		it = list.Item{Rich: func(c list.Style) []ui.Span { return []ui.Span{{Text: title, Style: s.TextColor(c.Secondary)}} }}
	}
	if keys := e.row.Keys; keys != "" {
		it.Trailing = func() { badge.Keys(keys) }
	}
	i := e.index
	accept := func() {
		st.Selected.Set(i)
		if o.OnAccept != nil {
			o.OnAccept(i)
		}
	}
	it.OnClick = accept
	if o.OnSelect != nil {
		it.OnClick = func() {
			st.Selected.Set(i)
			o.OnSelect(i)
		}
		it.OnDoubleClick = func() {
			if ui.Current().Modifiers() == 0 {
				accept()
			}
		}
	}
	list.Row(list.State{Row: r, Focused: func() bool { return true }}, it)
	el := r.Element().Role(ui.RoleOption).Label(rowLabel(e.row)).PositionInSet(e.place, e.count).AccessSelected(r.Selected)
	if o.Input != nil {
		ui.Effect(func() {
			if !r.Selected() {
				return
			}
			if in := o.Input(); in.Valid() {
				in.ActiveDescendant(el)
			}
		})
	}
}

func entries(rows []Row) []entry {
	out := make([]entry, len(rows))
	count := 0
	for i, r := range rows {
		out[i] = entry{index: i, row: r}
		if r.Kind != RowHeader {
			count++
			out[i].place = count
		}
	}
	for i := range out {
		out[i].count = count
	}
	return out
}

func items(rows []Row) int {
	n := 0
	for _, r := range rows {
		switch r.Kind {
		case RowItem:
			n++
		case RowMore:
			n += r.Hidden
		}
	}
	return n
}

func resultCount(n int) string {
	switch n {
	case 0:
		return noResults
	case 1:
		return oneResult
	}
	return strconv.Itoa(n) + manyResults
}

func rowLabel(row Row) string {
	if row.Kind == RowItem {
		return list.AccessName(row.Item)
	}
	return row.Title
}

func header(p *token.Palette, row Row) {
	ui.Row().Style(headerRow, s.Background(p.Layer.QuickInput)).Children(func() {
		token.TextTitle.Apply(ui.Text(token.TextTitle.Format(row.Title))).Style(s.TextColor(p.Text.Secondary), s.SingleLine(true)).AccessHidden(true)
	})
}
