package pane

import (
	"github.com/ZerGo0/editor/internal/design/token"
	s "github.com/egoist/mygo/style"
	"github.com/egoist/mygo/ui"
)

type SashOptions struct {
	Label    string
	Rows     bool
	OnResize func(SashResult)
}

type SashResult struct {
	Delta float32
	Held  bool
	Reset bool
}

var sashLayer = s.Of(s.NoShrink(true), s.ZIndex(token.LayerSticky.Z()))

func sashAnchor(rows bool, before func() float32) ui.Element {
	size := token.SashSize.Px()
	anchor := ui.Box().Style(sashLayer)
	if rows {
		return anchor.Style(s.Height(size), s.Width(s.Fill), s.Margin(func() s.Edges {
			b := before()
			return s.Pad(-b, 0, b-size, 0)
		}))
	}
	return anchor.Style(s.Width(size), s.Height(s.Fill), s.Margin(func() s.Edges {
		b := before()
		return s.Pad(0, b-size, 0, -b)
	}))
}

func Sash(o SashOptions) ui.Element {
	p := token.Of()
	cursor, back, forth := s.CursorResizeColumn, ui.KeyLeft, ui.KeyRight
	length := s.Width(token.SashSize.Px())
	if o.Rows {
		cursor, back, forth = s.CursorResizeRow, ui.KeyUp, ui.KeyDown
		length = s.Height(token.SashSize.Px())
	}
	held := ui.NewSignal(false)
	lit := s.Background(p.Accent.Focus)
	sash := ui.Box().Style(s.Position(s.Absolute), s.Cursor(cursor), s.ZIndex(token.LayerSticky.Z()), length,
		s.Hover(lit), s.FocusVisible(lit), s.When(held, lit)).Focusable().
		Role(ui.RoleSplitter).Label(o.Label).Tooltip(o.Label)
	along := func(ev ui.PointerEvent) float32 {
		if o.Rows {
			return ev.Window.Y
		}
		return ev.Window.X
	}
	var last float32
	sash.OnPointer(func(ev ui.PointerEvent) {
		switch {
		case ev.Button != 0:
		case ev.Kind == ui.PointerPress && ev.Clicks == 2:
			o.OnResize(SashResult{Reset: true})
		case ev.Kind == ui.PointerPress:
			last = along(ev)
			held.Set(true)
			o.OnResize(SashResult{Held: true})
		case ev.Kind == ui.PointerMove && held.Peek():
			at := along(ev)
			d := at - last
			last = at
			if d != 0 {
				o.OnResize(SashResult{Held: true, Delta: d})
			}
		case (ev.Kind == ui.PointerRelease || ev.Kind == ui.PointerCancel) && held.Peek():
			held.Set(false)
			o.OnResize(SashResult{})
		}
	})
	step := token.SashKeyStep.Px()
	sash.OnShortcut(0, back, func() { o.OnResize(SashResult{Delta: -step}) })
	sash.OnShortcut(0, forth, func() { o.OnResize(SashResult{Delta: step}) })
	sash.OnShortcut(0, ui.KeyEnter, func() { o.OnResize(SashResult{Reset: true}) })
	return sash
}
