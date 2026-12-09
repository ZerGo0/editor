package workspace

import (
	"os"
	"slices"

	"github.com/ZerGo0/editor/internal/design/chrome"
	"github.com/ZerGo0/editor/internal/design/token"
	"github.com/ZerGo0/editor/internal/layout"
	"github.com/ZerGo0/editor/internal/workspace/filetree"
	s "github.com/egoist/mygo/style"
	"github.com/egoist/mygo/ui"
)

const (
	dropEdgeShare  = 0.1
	dropSideThirds = 3
	dropSplitShare = 50
)

type dropPlace struct {
	split bool
	side  layout.Direction
}

type dropRequest struct {
	group   *layout.Group
	at      int
	place   dropPlace
	copying bool
}

type dropHandlers struct {
	over func(v any, in bool)
	move func(v any, at ui.Point)
	drop func(v any, at ui.Point)
}

func dropPlaceAt(x, y, w, h float32) dropPlace {
	if w <= 0 || h <= 0 {
		return dropPlace{}
	}
	edgeX, edgeY := w*dropEdgeShare, h*dropEdgeShare
	if x > edgeX && x < w-edgeX && y > edgeY && y < h-edgeY {
		return dropPlace{}
	}
	switch third := w / dropSideThirds; {
	case x < third:
		return dropPlace{true, layout.Left}
	case x > third*(dropSideThirds-1):
		return dropPlace{true, layout.Right}
	case y < h/2:
		return dropPlace{true, layout.Up}
	}
	return dropPlace{true, layout.Down}
}

func overlayAttr(p dropPlace) s.Attr {
	if !p.split {
		return s.Of(s.Top(0), s.Left(0), s.Right(0), s.Bottom(0))
	}
	switch p.side {
	case layout.Left:
		return s.Of(s.Top(0), s.Left(0), s.Bottom(0), s.Width(s.Percent(dropSplitShare)))
	case layout.Right:
		return s.Of(s.Top(0), s.Right(0), s.Bottom(0), s.Width(s.Percent(dropSplitShare)))
	case layout.Up:
		return s.Of(s.Top(0), s.Left(0), s.Right(0), s.Height(s.Percent(dropSplitShare)))
	}
	return s.Of(s.Left(0), s.Right(0), s.Bottom(0), s.Height(s.Percent(dropSplitShare)))
}

func copyHeld() bool {
	return ui.Current().Modifiers()&ui.Alt != 0
}

func acceptDrops(el ui.Element, h dropHandlers) {
	acceptDropsOf[tabDrag](el, h)
	acceptDropsOf[filetree.Paths](el, h)
}

func acceptDropsOf[T any](el ui.Element, h dropHandlers) {
	el.OnDragOver(func(v T, in bool) { h.over(v, in) })
	el.OnDragMove(func(v T, at ui.Point) { h.move(v, at) })
	el.OnDrop(func(v T, at ui.Point) { h.drop(v, at) })
}

type areaTarget struct {
	place   *ui.Signal[dropPlace]
	hovered *ui.Signal[bool]
}

func (w *Workspace) areaDrop(*layout.Group) *areaTarget {
	return &areaTarget{place: ui.NewSignal(dropPlace{}), hovered: ui.NewSignal(false)}
}

func (t *areaTarget) overlay() {
	p := token.Of()
	ui.Box().Style(s.Position(s.Absolute), s.Background(p.List.Drop), s.Dynamic(func() s.Attr { return overlayAttr(t.place.Get()) })).
		PassThrough(true).Hidden(func() bool { return !t.hovered.Get() })
}

func (w *Workspace) attachAreaDrop(area ui.Element, g *layout.Group, t *areaTarget) {
	placeAt := func(v any, at ui.Point) (dropPlace, bool) {
		if d, ok := v.(tabDrag); ok && d.group == g && len(g.Tabs) == 1 && !copyHeld() {
			return dropPlace{}, false
		}
		x, y, _ := area.WindowToLocal(at.X, at.Y)
		b := area.Bounds()
		return dropPlaceAt(x, y, b.W, b.H), true
	}
	acceptDrops(area, dropHandlers{
		over: func(v any, in bool) {
			if !in {
				t.hovered.Set(false)
			}
		},
		move: func(v any, at ui.Point) {
			p, ok := placeAt(v, at)
			t.place.Set(p)
			t.hovered.Set(ok)
		},
		drop: func(v any, at ui.Point) {
			t.hovered.Set(false)
			if p, ok := placeAt(v, at); ok {
				w.drop(v, dropRequest{group: g, at: layout.AfterActive, place: p, copying: copyHeld()})
				w.layoutChanged()
			}
		},
	})
	area.OnFileDrop(func(files []string) { w.dropFiles(files, dropRequest{group: g, at: layout.AfterActive}) })
}

func (w *Workspace) tabStripDrop(el ui.Element, g *layout.Group, at int) func() chrome.DropMark {
	hovered, after := ui.NewSignal(false), ui.NewSignal(false)
	request := func(p ui.Point) dropRequest {
		idx := at
		if at < len(g.Tabs) && chrome.DropSide(el, p) == chrome.DropAfter {
			idx++
		}
		return dropRequest{group: g, at: idx, copying: copyHeld()}
	}
	side := func(p ui.Point) { after.Set(at < len(g.Tabs) && chrome.DropSide(el, p) == chrome.DropAfter) }
	var last ui.Point
	acceptDrops(el, dropHandlers{
		over: func(_ any, in bool) { hovered.Set(in) },
		move: func(_ any, p ui.Point) { side(p) },
		drop: func(v any, p ui.Point) {
			hovered.Set(false)
			w.drop(v, request(p))
			w.layoutChanged()
		},
	})
	el.OnFileDragOver(func(in bool) { hovered.Set(in) })
	el.OnFileDragMove(func(p ui.Point) {
		last = p
		side(p)
	})
	el.OnFileDrop(func(files []string) {
		hovered.Set(false)
		w.dropFiles(files, request(last))
	})
	return func() chrome.DropMark {
		switch {
		case !hovered.Get():
			return chrome.DropNone
		case after.Get():
			return chrome.DropAfter
		}
		return chrome.DropBefore
	}
}

func (w *Workspace) dropFiles(files []string, r dropRequest) {
	for _, p := range files {
		if info, err := os.Stat(p); err == nil && info.IsDir() && w.env.OpenFolder != nil {
			w.env.OpenFolder(w.win, p, false)
		}
	}
	w.drop(filetree.Paths(files), r)
	w.layoutChanged()
}

func (w *Workspace) drop(v any, r dropRequest) {
	groups := w.layout.Groups()
	if !slices.Contains(groups, r.group) {
		return
	}
	to := r.group
	switch v := v.(type) {
	case tabDrag:
		if !slices.Contains(groups, v.group) || v.group.Index(v.tab) < 0 {
			return
		}
		if r.place.split && v.group == r.group && len(r.group.Tabs) == 1 && !r.copying {
			return
		}
		if r.place.split {
			if to = w.addGroup(r.group, r.place.side); to == nil {
				return
			}
		}
		w.moveTab(v, to, r.at, r.copying)
	case filetree.Paths:
		files := slices.DeleteFunc(slices.Clone(v), isDir)
		if len(files) == 0 {
			return
		}
		if r.place.split {
			if to = w.addGroup(r.group, r.place.side); to == nil {
				return
			}
		}
		w.openDropped(to, files)
	}
}

func isDir(p string) bool {
	info, err := os.Stat(p)
	return err != nil || info.IsDir()
}

func (w *Workspace) openDropped(g *layout.Group, files []string) {
	w.setActive(g)
	for _, p := range files {
		w.OpenFile(p, false, true)
	}
}
