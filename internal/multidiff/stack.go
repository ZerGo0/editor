package multidiff

import (
	"github.com/ZerGo0/editor/internal/design/filediff"
	"github.com/ZerGo0/editor/internal/design/token"
	"github.com/egoist/mygo/ui"
)

const stackOverscan = 0.5

type stack struct {
	scroll  ui.ScrollState
	heights map[any]float32
	anchor  any
	offset  float32
	wroteY  float32
	viewH   float32
	target  int
	aimed   bool
	first   int
	linePx  float32
	y       float32
	tops    []float32
}

func (s *stack) scrollTo(row int) { s.target, s.aimed = row, true }

func (v *View) stackView(c *ui.Context, o Options) {
	s := &v.stack
	if s.heights == nil {
		s.heights = map[any]float32{}
	}
	s.linePx = v.lineHeight()
	if s.viewH == 0 {
		_, s.viewH = c.Size()
	}
	tops := v.tops(nil)
	if s.scroll.Y != s.wroteY && !s.aimed {
		s.anchor, s.offset = v.anchorAt(tops, s.scroll.Y)
	}
	y := v.place(tops)
	over := s.viewH * stackOverscan
	first, last := v.rowAt(tops, y-over), v.rowAt(tops, y+s.viewH+over)
	pin := v.pinRow(tops, y)
	s.y, s.tops = y, tops
	var built []int
	var els []ui.Element
	var content ui.Element
	changed := false
	build := func(i int) {
		el, grew := v.row(c, i, o)
		built, els = append(built, i), append(els, el)
		changed = changed || grew
	}
	scroll := ui.Scroll(c.Key("stack")).TrackScroll(&s.scroll).Grow(1).FillWidth().MinHeight(0).
		Role(ui.RoleList).Label(diffsLabelPrefix + o.Label).TabStop(false)
	scroll.Children(func() {
		content = ui.Column(c.Key("stack-content")).FillWidth()
		content.Children(func() {
			if pin >= 0 && pin < first {
				build(pin)
			}
			for i := first; i <= last && i < len(v.rows); i++ {
				build(i)
			}
		})
	})
	if changed {
		c.Invalidate()
	}
	tops = v.tops(tops)
	y = v.place(tops)
	total := tops[len(v.rows)]
	y = max(0, min(y, total-s.viewH))
	s.anchor, s.offset = v.anchorAt(tops, y)
	s.aimed = false
	content.Height(total)
	pin = v.pinRow(tops, y)
	for k, i := range built {
		top := tops[i]
		if i == pin {
			top = max(top, min(y, tops[i+2]-v.height(i)))
			els[k].ZIndex(token.LayerSticky.Z())
		}
		els[k].Top(top)
	}
	s.scroll.Y, s.wroteY = y, y
	s.viewH = scroll.Bounds().H
	s.first = v.rowAt(tops, y)
}

func (v *View) row(c *ui.Context, i int, o Options) (ui.Element, bool) {
	rw := v.rows[i]
	e := &v.entries[rw.entry]
	key := v.rowKey(i)
	rc := c.Key(key)
	el := ui.Column(rc).Absolute().Left(0).Right(0)
	h := el.Bounds().H
	grew := false
	if old, ok := v.stack.heights[key]; h > 0 && (!ok || old != h) {
		v.stack.heights[key] = h
		grew = true
	}
	el.Children(func() {
		switch rw.kind {
		case rowSection:
			e.Section(rc)
		case rowHeader:
			v.header(rc, e, o)
		default:
			v.body(rc, e, o)
		}
	})
	return el, grew
}

func (v *View) height(i int) float32 {
	if h, ok := v.stack.heights[v.rowKey(i)]; ok {
		return h
	}
	rw := v.rows[i]
	switch rw.kind {
	case rowHeader:
		return filediff.Height()
	case rowSection:
		return token.RowHeight.Px()
	}
	return v.placeholderHeight(v.files[v.entries[rw.entry].Key]) + filediff.CardGap + token.BorderWidth.Px()
}

func (v *View) tops(buf []float32) []float32 {
	buf = append(buf[:0], 0)
	var y float32
	for i := range v.rows {
		y += v.height(i)
		buf = append(buf, y)
	}
	return buf
}

func (v *View) rowAt(tops []float32, y float32) int {
	lo, hi := 0, len(v.rows)-1
	for lo < hi {
		mid := (lo + hi + 1) / 2
		if tops[mid] <= y {
			lo = mid
		} else {
			hi = mid - 1
		}
	}
	return max(lo, 0)
}

func (v *View) anchorAt(tops []float32, y float32) (any, float32) {
	if len(v.rows) == 0 {
		return nil, 0
	}
	i := v.rowAt(tops, y)
	return v.rowKey(i), y - tops[i]
}

func (v *View) place(tops []float32) float32 {
	s := &v.stack
	if s.aimed && s.target >= 0 && s.target < len(v.rows) {
		s.anchor, s.offset = v.rowKey(s.target), 0
		if v.rows[s.target].kind == rowBody && s.target > 0 {
			s.offset = -v.height(s.target - 1)
		}
	}
	for i := range v.rows {
		if v.rowKey(i) == s.anchor {
			return tops[i] + s.offset
		}
	}
	return s.scroll.Y
}

func (v *View) pinRow(tops []float32, y float32) int {
	if len(v.rows) == 0 {
		return -1
	}
	i := v.rowAt(tops, y)
	if v.rows[i].kind == rowBody && i > 0 {
		i--
	}
	if v.rows[i].kind != rowHeader || i+1 >= len(v.rows) || v.rows[i+1].kind != rowBody {
		return -1
	}
	return i
}
