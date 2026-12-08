package multidiff

import (
	"github.com/ZerGo0/editor/internal/design/filediff"
	"github.com/ZerGo0/editor/internal/design/token"
	s "github.com/egoist/mygo/style"
	"github.com/egoist/mygo/ui"
	"github.com/egoist/mygo/ui/editor"
)

type findTrack struct {
	side  editor.DiffSide
	caret int
}

func (v *View) pinFindBar(f *File, d *editor.DiffState, diff *ui.Element) {
	render := d.RenderFindBar
	d.RenderFindBar = func(bar ui.Element, fb *editor.FindBar) {
		render(bar, fb)
		bar.Style(s.Y(func() float32 {
			v.scroll.Y()
			return v.headerCover(*diff, bar)
		}))
		v.revealMatches(f, d, fb, *diff, bar)
	}
}

func (v *View) headerCover(diff, bar ui.Element) float32 {
	if v.list == nil || !v.list.Valid() || !diff.Valid() {
		return 0
	}
	h := filediff.Height()
	top := v.list.LayoutBounds().Y
	_, at := diff.LocalToWindow(0, 0)
	room := diff.Shown().H - bar.LayoutBounds().H - 2*token.GapInline.Px()
	return max(0, min(h, top+h-max(at, top), room))
}

func (v *View) revealMatches(f *File, d *editor.DiffState, fb *editor.FindBar, diff, bar ui.Element) {
	ui.Watch(fb.Status().Get, func(string, string) {
		side, caret := d.ActiveSide(), d.Cursor()
		moved := side != f.find.side || caret != f.find.caret
		f.find = findTrack{side: side, caret: caret}
		if moved {
			v.later(func() { v.centerMatch(f, d, diff, bar) })
		}
	})
}

func (v *View) centerMatch(f *File, d *editor.DiffState, diff, bar ui.Element) {
	if f.mark == nil || v.list == nil || !v.list.Valid() || !diff.Valid() || !bar.Valid() {
		return
	}
	top := float32(d.LineTop(d.ActiveSide(), d.CursorPos().Line))
	line := v.lineHeight()
	view := v.list.LayoutBounds()
	_, barTop := bar.LocalToWindow(0, 0)
	_, y := diff.LocalToWindow(0, top)
	if y >= barTop+bar.LayoutBounds().H && y+line <= view.Y+view.H {
		return
	}
	f.mark(top, line, s.Center)
}
