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

func dropOverlay(p dropPlace) {
	// TODO(mygo 1.0): .Background(token.Of().List.Drop) became an attribute of a style made once, as the view runs once: if it changes, give the attribute a signal or a function reading signals, s.Background(func() … {…}), or the style s.Dynamic(func() s.Attr {…})
	box := ui.Box().Style(s.Position(s.Absolute), s.Background(token.Of().List.Drop)).PassThrough(true)
	if !p.split {
		// TODO(mygo 1.0): .Bottom is an attribute now: put s.Bottom(…) in the element's Style, given a signal or a function of the state
		// TODO(mygo 1.0): .Right is an attribute now: put s.Right(…) in the element's Style, given a signal or a function of the state
		// TODO(mygo 1.0): .Left is an attribute now: put s.Left(…) in the element's Style, given a signal or a function of the state
		// TODO(mygo 1.0): .Top is an attribute now: put s.Top(…) in the element's Style, given a signal or a function of the state
		box.Top(0).Left(0).Right(0).Bottom(0)
		return
	}
	switch p.side {
	case layout.Left:
		// TODO(mygo 1.0): .WidthPercent is an attribute now: put s.Width(…) in the element's Style, given a signal or a function of the state
		// TODO(mygo 1.0): .Bottom is an attribute now: put s.Bottom(…) in the element's Style, given a signal or a function of the state
		// TODO(mygo 1.0): .Left is an attribute now: put s.Left(…) in the element's Style, given a signal or a function of the state
		// TODO(mygo 1.0): .Top is an attribute now: put s.Top(…) in the element's Style, given a signal or a function of the state
		box.Top(0).Left(0).Bottom(0).WidthPercent(dropSplitShare)
	case layout.Right:
		// TODO(mygo 1.0): .WidthPercent is an attribute now: put s.Width(…) in the element's Style, given a signal or a function of the state
		// TODO(mygo 1.0): .Bottom is an attribute now: put s.Bottom(…) in the element's Style, given a signal or a function of the state
		// TODO(mygo 1.0): .Right is an attribute now: put s.Right(…) in the element's Style, given a signal or a function of the state
		// TODO(mygo 1.0): .Top is an attribute now: put s.Top(…) in the element's Style, given a signal or a function of the state
		box.Top(0).Right(0).Bottom(0).WidthPercent(dropSplitShare)
	case layout.Up:
		// TODO(mygo 1.0): .HeightPercent is an attribute now: put s.Height(…) in the element's Style, given a signal or a function of the state
		// TODO(mygo 1.0): .Right is an attribute now: put s.Right(…) in the element's Style, given a signal or a function of the state
		// TODO(mygo 1.0): .Left is an attribute now: put s.Left(…) in the element's Style, given a signal or a function of the state
		// TODO(mygo 1.0): .Top is an attribute now: put s.Top(…) in the element's Style, given a signal or a function of the state
		box.Top(0).Left(0).Right(0).HeightPercent(dropSplitShare)
	default:
		// TODO(mygo 1.0): .HeightPercent is an attribute now: put s.Height(…) in the element's Style, given a signal or a function of the state
		// TODO(mygo 1.0): .Bottom is an attribute now: put s.Bottom(…) in the element's Style, given a signal or a function of the state
		// TODO(mygo 1.0): .Right is an attribute now: put s.Right(…) in the element's Style, given a signal or a function of the state
		// TODO(mygo 1.0): .Left is an attribute now: put s.Left(…) in the element's Style, given a signal or a function of the state
		box.Left(0).Right(0).Bottom(0).HeightPercent(dropSplitShare)
	}
}

func copyHeld() bool {
	c := ui.Current()
	return c.Modifiers()&ui.Alt != 0
}

func (w *Workspace) areaDrop(area ui.Element, g *layout.Group) {
	copying := copyHeld()
	place := func(v any) (dropPlace, bool) {
		if d, ok := v.(tabDrag); ok && d.group == g && len(g.Tabs) == 1 && !copying {
			return dropPlace{}, false
		}
		// TODO(mygo 1.0): PointerPosition is gone: .OnPointerMove(func(x, y float32) { … }), or X and Y of .OnPointer's ui.PointerEvent
		x, y, _ := area.PointerPosition()
		b := area.Bounds()
		return dropPlaceAt(x, y, b.W, b.H), true
	}
	if v := draggedOver(area); v != nil {
		if p, ok := place(v); ok {
			dropOverlay(p)
		}
	}
	if v := droppedValue(area); v != nil {
		if p, ok := place(v); ok {
			w.queueDrop(v, dropRequest{group: g, at: layout.AfterActive, place: p, copying: copying})
		}
	}
	// TODO(mygo 1.0): DroppedFiles() is gone: use .OnFileDrop(func(files []string) { … })
	if files := area.DroppedFiles(); len(files) > 0 {
		w.dropFiles(files, dropRequest{group: g, at: layout.AfterActive})
	}
}

func (w *Workspace) tabStripDrop(el ui.Element, g *layout.Group, at int) chrome.DropMark {
	// TODO(mygo 1.0): DroppedFiles() is gone: use .OnFileDrop(func(files []string) { … })
	over, dropped, files := draggedOver(el), droppedValue(el), el.DroppedFiles()
	if over == nil && dropped == nil && len(files) == 0 {
		return chrome.DropNone
	}
	mark := chrome.DropBefore
	if at < len(g.Tabs) && chrome.DropSide(el) == chrome.DropAfter {
		at++
		mark = chrome.DropAfter
	}
	req := dropRequest{group: g, at: at, copying: copyHeld()}
	if dropped != nil {
		w.queueDrop(dropped, req)
	}
	if len(files) > 0 {
		w.dropFiles(files, req)
	}
	if over == nil {
		return chrome.DropNone
	}
	return mark
}

func (w *Workspace) dropFiles(files []string, r dropRequest) {
	for _, p := range files {
		if info, err := os.Stat(p); err == nil && info.IsDir() && w.env.OpenFolder != nil {
			w.env.OpenFolder(w.win, p, false)
		}
	}
	w.queueDrop(filetree.Paths(files), r)
}

func (w *Workspace) queueDrop(v any, r dropRequest) {
	w.update(func() { w.drop(v, r) })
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
	w.active = g
	for _, p := range files {
		w.OpenFile(p, false, true)
	}
}

func droppedValue(el ui.Element) any {
	// TODO(mygo 1.0): ui.Drop is gone: use el.OnDrop(func(v T, at ui.Point) { … })
	if v, ok := ui.Drop[any](el); ok && isWorkbenchDrag(v) {
		return v
	}
	return nil
}

func draggedOver(el ui.Element) any {
	// TODO(mygo 1.0): ui.DragOver is gone: use el.OnDragOver(func(v T, over bool) { … })
	if v, ok := ui.DragOver[any](el); ok && isWorkbenchDrag(v) {
		return v
	}
	return nil
}

func isWorkbenchDrag(v any) bool {
	switch v.(type) {
	case tabDrag, filetree.Paths:
		return true
	}
	return false
}
