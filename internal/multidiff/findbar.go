package multidiff

import (
	"slices"

	"github.com/ZerGo0/editor/internal/design/token"
	"github.com/egoist/mygo/ui"
	"github.com/egoist/mygo/ui/editor"
)

type findMark struct {
	query   string
	current int
}

type findTrack struct {
	seen, last []findMark
	barH       float32
	side       editor.DiffSide
	caret      int
}

func (v *View) pinFindBar(d *editor.DiffState, e *Entry, f *File) {
	render := d.RenderFindBar
	t := &f.find
	t.seen = t.seen[:0]
	d.RenderFindBar = func(c *ui.Context, bar ui.Element, fb *editor.FindBar) {
		render(c, bar, fb)
		_, current := fb.Matches()
		t.seen = append(t.seen, findMark{*fb.Query(), current})
		t.barH = bar.Bounds().H
		bar.Top(v.findBarTop(e, t.barH))
	}
}

func (v *View) revealMatch(c *ui.Context, e *Entry, f *File, d *editor.DiffState) {
	t := &f.find
	side, caret := d.ActiveSide(), d.Cursor()
	moved := side != t.side || caret != t.caret
	found := !slices.Equal(t.seen, t.last)
	t.side, t.caret = side, caret
	t.last = append(t.last[:0], t.seen...)
	view, ok := v.bodyView(e)
	if !moved || !found || len(t.seen) == 0 || !ok {
		return
	}
	s := &v.stack
	top := float32(d.LineTop(side, d.CursorPos().Line))
	if top >= v.findBarTop(e, t.barH)+t.barH && top+s.linePx <= view+s.viewH {
		return
	}
	ui.Box(c.Key("find-match")).Absolute().Top(top).Left(0).Width(token.BorderWidth.Px()).Height(s.linePx).AccessHidden(true).
		ScrollIntoView(ui.ScrollIntoViewOptions{Block: ui.ScrollCenter})
}

func (v *View) findBarTop(e *Entry, barH float32) float32 {
	gap := token.GapInline.Px()
	view, ok := v.bodyView(e)
	if !ok {
		return gap
	}
	covered := view + v.height(v.headerRow[e.Key])
	room := v.files[e.Key].height - barH - 2*gap
	return gap + max(0, min(covered, room))
}

func (v *View) bodyView(e *Entry) (float32, bool) {
	s := &v.stack
	header, ok := v.headerRow[e.Key]
	if body := header + 1; ok && body < len(s.tops) {
		return s.y - s.tops[body], true
	}
	return 0, false
}
