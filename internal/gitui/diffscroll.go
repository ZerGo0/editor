package gitui

import (
	"github.com/ZerGo0/editor/internal/design/scrollbar"
	"github.com/ZerGo0/editor/internal/design/token"
	s "github.com/egoist/mygo/style"
	"github.com/egoist/mygo/ui"
	"github.com/egoist/mygo/ui/editor"
)

const percentWhole float32 = 100

type diffBar struct {
	bar ui.Scrollbar
	scrollbar.Drag
}

func oldPaneWidth(total, splitPercent float32) float32 {
	room := max(total-token.SeparatorWidth.Px(), 0)
	if splitPercent > 0 {
		return room * min(splitPercent, percentWhole) / percentWhole
	}
	return room / 2
}

func (t *diffTab) oldSideBar(room ui.Rect, style ui.ScrollbarStyle) (ui.Scrollbar, bool) {
	d := t.state
	if d == nil || editor.DiffLayout(t.layout.Peek()) != editor.DiffSplit || room.W <= 0 {
		return ui.Scrollbar{}, false
	}
	view := float32(d.ViewportHeight())
	content := max(float32(d.LineTop(editor.DiffNew, d.New.LineCount())), view)
	return ui.Scrollbar{
		Box:  ui.Rect{X: room.X, Y: room.Y, W: oldPaneWidth(room.W, float32(d.SplitPercent)), H: view},
		View: view, Content: content, Offset: float32(d.ScrollY()), Style: style,
	}, true
}

func (t *diffTab) diffWithBars(d *editor.DiffState) {
	c := ui.Current()
	pal := token.Of()
	style := token.ScrollbarStyle(pal)
	hovered := false
	var track ui.Element
	d.OnView = func() {
		t.syncSplit()
		track.Repaint()
	}
	wrap := ui.Column().Style(s.Grow(1), s.Width(s.Fill), s.MinHeight(0))
	wrap.OnHover(func(in bool) {
		hovered = in
		track.Repaint()
	})
	wrap.ObserveInput(func(ev ui.InputEvent) {
		switch ev.Kind {
		case ui.InputKeyDown, ui.InputPointerDown, ui.InputPointerUp:
			c.Post(func() { t.caret.Set(t.caret.Peek() + 1) })
			if ev.Kind == ui.InputPointerUp {
				track.Repaint()
			}
		}
	})
	wrap.Children(func() {
		editor.DiffView(d).Style(s.Grow(1), s.Width(s.Fill))
		track = ui.Box().Style(s.Position(s.Absolute), s.Top(0), s.Bottom(0), s.Left(0), s.Right(0)).AccessHidden(true).
			Draw(func(p *ui.Painter, r ui.Rect) { t.paintOldBar(p, r, style, hovered) }).
			HitTest(t.hitOldBar).
			OnPointer(func(ev ui.PointerEvent) {
				t.pointerOldBar(ev)
				track.Repaint()
			})
	})
}

func (t *diffTab) paintOldBar(p *ui.Painter, r ui.Rect, style ui.ScrollbarStyle, hovered bool) {
	bar, ok := t.oldSideBar(r, style)
	t.bar.bar = bar
	if !ok || !bar.Scrolls() {
		return
	}
	p.ScrollbarTrack(bar)
	if hovered || t.bar.Active {
		p.ScrollbarThumb(bar, ui.ScrollbarState{Dragging: t.bar.Active})
	}
}

func (t *diffTab) localBar() (ui.Scrollbar, bool) {
	bar := t.bar.bar
	if !bar.Scrolls() {
		return bar, false
	}
	bar.Box.X, bar.Box.Y = 0, 0
	return bar, true
}

func (t *diffTab) hitOldBar(x, y float32, _ ui.Rect) bool {
	bar, ok := t.localBar()
	if !ok {
		return t.bar.Active
	}
	track := bar.Style.TrackWidth
	return t.bar.Active || x >= bar.Box.W-track && x <= bar.Box.W && y >= 0 && y <= bar.Box.H
}

func (t *diffTab) pointerOldBar(ev ui.PointerEvent) {
	bar, ok := t.localBar()
	if !ok {
		return
	}
	switch ev.Kind {
	case ui.PointerPress:
		if offset, jumped := t.bar.Press(bar, ev.Y); jumped {
			t.state.SetScrollY(float64(offset))
		}
	case ui.PointerMove:
		if t.bar.Active {
			t.state.SetScrollY(float64(t.bar.Offset(bar, ev.Y)))
		}
	case ui.PointerRelease, ui.PointerCancel:
		t.bar.Active = false
	}
}
