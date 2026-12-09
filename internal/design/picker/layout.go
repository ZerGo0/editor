package picker

import (
	"math"

	"github.com/ZerGo0/editor/internal/design/token"
	s "github.com/egoist/mygo/style"
	"github.com/egoist/mygo/ui"
)

const resizeLabel = "Resize Dialog "

type Layout struct {
	Width   int `json:"width,omitempty"`
	Height  int `json:"height,omitempty"`
	Preview int `json:"preview,omitempty"`
	X       int `json:"x,omitempty"`
	Y       int `json:"y,omitempty"`
}

type handle struct {
	name   string
	x, y   float32
	cursor s.CursorShape
}

var handles = [...]handle{
	{"Top", 0, -1, s.CursorResizeNS},
	{"Bottom", 0, 1, s.CursorResizeNS},
	{"Left", -1, 0, s.CursorResizeEW},
	{"Right", 1, 0, s.CursorResizeEW},
	{"Top Left", -1, -1, s.CursorResizeNWSE},
	{"Bottom Right", 1, 1, s.CursorResizeNWSE},
	{"Top Right", 1, -1, s.CursorResizeNESW},
	{"Bottom Left", -1, 1, s.CursorResizeNESW},
}

var handleShape = s.Of(s.Position(s.Absolute), s.ZIndex(token.LayerSticky.Z()))

func whole(v float32) float32 { return float32(math.Round(float64(v))) }

func fit(v, lo, win float32) float32 {
	if win <= 0 {
		return max(v, lo)
	}
	hi := win - 2*token.GapControl.Px()
	return max(min(v, hi), min(lo, hi))
}

func centered(v, win float32) float32 {
	if win > 0 && int(win-v)%2 != 0 {
		return v - 1
	}
	return v
}

func (l Layout) frame(win ui.Size) (w, h float32) {
	w, h = token.SearchPopupWidth.Px(), token.SearchPopupHeight.Px()
	if l.Width > 0 {
		w = float32(l.Width)
	}
	if l.Height > 0 {
		h = float32(l.Height)
	}
	w, h = fit(w, token.SearchPopupMinWidth.Px(), win.Width), fit(h, token.SearchPopupMinHeight.Px(), win.Height)
	return centered(w, win.Width), centered(h, win.Height)
}

func (l Layout) placed(win ui.Size) Layout {
	if win.Width > 0 && win.Height > 0 {
		w, h := l.frame(win)
		l.X, l.Y = int(within(float32(l.X), win.Width, w)), int(within(float32(l.Y), win.Height, h))
	}
	return l
}

func within(v, win, size float32) float32 {
	room := max(0, whole((win-size)/2-token.GapControl.Px()))
	return max(min(v, room), -room)
}

func place(panel ui.Element, layout *ui.Signal[Layout], win ui.Reader[ui.Size]) {
	placed := ui.NewMemo(func() Layout { return layout.Get().placed(win.Get()) })
	ui.Watch(placed.Get, func(l, _ Layout) { layout.Set(l) })
	panel.Style(
		s.MaxWidth(func() float32 { w, _ := layout.Get().frame(win.Get()); return w }),
		s.Height(func() float32 { _, h := layout.Get().frame(win.Get()); return h }),
		s.Shrink(1), s.MinHeight(0),
		s.X(func() float32 { return float32(placed.Get().X) }),
		s.Y(func() float32 { return float32(placed.Get().Y) }),
	)
}

func Grip(layout *ui.Signal[Layout], el ui.Element) ui.Element {
	var last ui.Point
	held := false
	return el.KeepFocus().OnPointer(func(ev ui.PointerEvent) {
		switch {
		case ev.Button != 0:
		case ev.Kind == ui.PointerPress && ev.Clicks == 2:
			l := layout.Peek()
			l.X, l.Y = 0, 0
			layout.Set(l)
			held = false
		case ev.Kind == ui.PointerPress:
			last, held = ev.Window, true
		case ev.Kind == ui.PointerMove && held:
			dx, dy := whole(ev.Window.X-last.X), whole(ev.Window.Y-last.Y)
			last.X, last.Y = last.X+dx, last.Y+dy
			l := layout.Peek()
			l.X += int(dx)
			l.Y += int(dy)
			layout.Set(l)
		case ev.Kind == ui.PointerRelease || ev.Kind == ui.PointerCancel:
			held = false
		}
	})
}

func (l Layout) previewHeight() float32 {
	if l.Preview > 0 {
		return float32(l.Preview)
	}
	return token.SearchPreviewHeight.Px()
}

func (l Layout) resized(win ui.Size, panel ui.Rect, h handle, dx, dy float32) Layout {
	if h.x != 0 {
		l.Width = int(fit(whole(panel.W+h.x*dx*2), token.SearchPopupMinWidth.Px(), win.Width))
	}
	if h.y != 0 {
		l.Height = int(fit(whole(panel.H+h.y*dy*2), token.SearchPopupMinHeight.Px(), win.Height))
	}
	return l
}

func (l Layout) resizedPreview(current, results, dy float32) Layout {
	lo := token.PaneMinHeight.Px()
	hi := current + results - lo
	l.Preview = int(max(min(whole(current-dy), hi), lo))
	return l
}

func (h handle) place() s.Attr {
	corner, thick := token.SashCorner.Px(), token.SashSize.Px()
	var at []s.Attr
	switch {
	case h.x == 0:
		at = append(at, s.Left(corner), s.Right(corner), s.Height(thick))
	case h.y == 0:
		at = append(at, s.Top(corner), s.Bottom(corner), s.Width(thick))
	default:
		at = append(at, s.Width(corner), s.Height(corner))
	}
	if h.x < 0 {
		at = append(at, s.Left(0))
	} else if h.x > 0 {
		at = append(at, s.Right(0))
	}
	if h.y < 0 {
		at = append(at, s.Top(0))
	} else if h.y > 0 {
		at = append(at, s.Bottom(0))
	}
	return s.Of(at...)
}

func sashes(layout *ui.Signal[Layout], win ui.Reader[ui.Size], panel ui.Element) {
	lit := s.Background(token.Of().Accent.Focus)
	for _, h := range handles {
		held := ui.NewSignal(false)
		el := ui.Box().Style(handleShape, h.place(), s.Cursor(h.cursor), s.Hover(lit), s.When(held, lit)).
			Role(ui.RoleSplitter).Label(resizeLabel + h.name).KeepFocus()
		var from ui.Point
		var start ui.Rect
		el.OnPointer(func(ev ui.PointerEvent) {
			switch {
			case ev.Button != 0:
			case ev.Kind == ui.PointerPress:
				from, start = ev.Window, panel.LayoutBounds()
				held.Set(true)
			case ev.Kind == ui.PointerMove && held.Peek():
				layout.Set(layout.Peek().resized(win.Peek(), start, h, ev.Window.X-from.X, ev.Window.Y-from.Y))
			case ev.Kind == ui.PointerRelease || ev.Kind == ui.PointerCancel:
				held.Set(false)
			}
		})
	}
}
