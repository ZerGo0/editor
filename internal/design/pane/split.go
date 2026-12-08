package pane

import (
	"math"

	"github.com/ZerGo0/editor/internal/design/token"
	s "github.com/egoist/mygo/style"
	"github.com/egoist/mygo/ui"
)

const fullPercent float32 = 100

type Snap int

const (
	SnapNone Snap = iota
	SnapFirst
	SnapSecond
)

type SplitOptions struct {
	Label     string
	Vertical  bool
	Percent   bool
	FirstMin  token.Size
	SecondMin token.Size
	Reset     float32
	Snap      Snap
	Hidden    *ui.Signal[bool]
	Divider   bool
}

type SplitState struct {
	total func() float32
}

func (st *SplitState) Total() float32 {
	if st.total == nil {
		return 0
	}
	return ui.Untrack(st.total)
}

type splitter struct {
	o        SplitOptions
	size     *ui.Signal[float32]
	room     ui.Reader[ui.Size]
	dragging *ui.Signal[bool]
	want     float32
}

var (
	growPane  = s.Grow(1)
	splitClip = s.Of(s.Shrink(1), s.Overflow(s.Clip))
)

func Split(st *SplitState, size *ui.Signal[float32], o SplitOptions, first, second func()) ui.Element {
	box := ui.Row()
	if o.Vertical {
		box = ui.Column()
	}
	box.Style(s.Align(s.Stretch), s.MinWidth(0), s.MinHeight(0))
	sp := &splitter{o: o, size: size, room: box.Size(), dragging: ui.NewSignal(false)}
	st.total = sp.total
	box.Children(func() {
		ui.Show(func() bool { return !sp.hidden() || o.Snap != SnapFirst }, func() {
			splitPane("split-first", o.Vertical).Style(s.Dynamic(sp.firstStyle)).Children(first)
		})
		sashAnchor(o.Vertical, sp.sashBefore).Key("split-sash").
			Hidden(func() bool { return sp.hidden() && !sp.dragging.Get() }).Children(func() {
			Sash(SashOptions{Label: o.Label, Rows: o.Vertical, OnResize: sp.resize}).Style(s.Top(0), s.Left(0), s.Bottom(0), s.Right(0))
		})
		if o.Divider {
			divider(o.Vertical, sp.dragging).Hidden(sp.hidden)
		}
		ui.Show(func() bool { return !sp.hidden() || o.Snap == SnapFirst }, func() {
			splitPane("split-second", o.Vertical).Style(s.Dynamic(sp.secondStyle)).Children(second)
		})
	})
	return box
}

func (sp *splitter) hidden() bool {
	return sp.o.Hidden != nil && sp.o.Hidden.Get() && sp.o.Snap != SnapNone
}

func (sp *splitter) total() float32 {
	room := sp.room.Get()
	t := room.Width
	if sp.o.Vertical {
		t = room.Height
	}
	if sp.o.Divider {
		t = max(t-token.SeparatorWidth.Px(), 0)
	}
	return t
}

func (sp *splitter) sashBefore() float32 {
	switch {
	case sp.hidden() && sp.o.Snap == SnapFirst:
		return 0
	case sp.hidden():
		return token.SashSize.Px()
	}
	return token.SashSize.Px() / 2
}

func (sp *splitter) share() float32 {
	return min(max(sp.size.Get(), 0), fullPercent) / fullPercent
}

func (sp *splitter) firstStyle() s.Attr {
	if sp.hidden() {
		return growPane
	}
	firstMin, _ := sp.o.mins()
	length := sp.size.Get()
	if sp.o.Percent {
		total, share := sp.total(), sp.share()
		if total <= 0 {
			return s.Of(s.Grow(share), s.Basis(0), sp.minLength(firstMin))
		}
		length = float32(math.Round(float64(share * total)))
	}
	if sp.o.Vertical {
		return s.Of(s.Height(length), sp.minLength(firstMin))
	}
	return s.Of(s.Width(length), sp.minLength(firstMin))
}

func (sp *splitter) secondStyle() s.Attr {
	if sp.hidden() {
		return growPane
	}
	_, secondMin := sp.o.mins()
	if sp.o.Percent && sp.total() <= 0 {
		return s.Of(s.Grow(1-sp.share()), s.Basis(0), sp.minLength(secondMin))
	}
	return s.Of(growPane, sp.minLength(secondMin))
}

func (sp *splitter) minLength(v float32) s.Attr {
	if sp.o.Vertical {
		return s.MinHeight(v)
	}
	return s.MinWidth(v)
}

func minOr(v token.Size) float32 {
	if v.Px() > 0 {
		return v.Px()
	}
	return token.SplitMinPane.Px()
}

func splitPane(key string, vertical bool) ui.Element {
	e := ui.Column().Key(key).Style(splitClip)
	if vertical {
		return e.Style(s.Width(s.Fill))
	}
	return e.Style(s.Height(s.Fill))
}

func divider(vertical bool, active *ui.Signal[bool]) ui.Element {
	p := token.Of()
	line := ui.Box().Key("split-divider").Style(s.NoShrink(true), s.Background(p.Border.Default), s.When(active, s.Background(p.Accent.Focus)))
	if vertical {
		return line.Style(s.Height(token.SeparatorWidth.Px()), s.Width(s.Fill))
	}
	return line.Style(s.Width(token.SeparatorWidth.Px()), s.Height(s.Fill))
}

func (sp *splitter) shown() float32 {
	total := sp.total()
	firstMin, secondMin := sp.o.mins()
	switch {
	case sp.hidden() && sp.o.Snap == SnapFirst:
		return 0
	case sp.hidden():
		return total
	case sp.o.Percent:
		return fitPane(sp.size.Get()*total/fullPercent, total, firstMin, secondMin)
	}
	return fitPane(sp.size.Get(), total, firstMin, secondMin)
}

func (o SplitOptions) mins() (first, second float32) {
	return minOr(o.FirstMin), minOr(o.SecondMin)
}

func fitPane(v, total, firstMin, secondMin float32) float32 {
	if total <= 0 {
		return v
	}
	return max(min(v, total-secondMin), min(firstMin, total/2))
}

func (sp *splitter) resize(r SashResult) {
	shown := sp.shown()
	switch {
	case r.Reset && sp.o.Reset > 0:
		sp.set(sp.o.Reset)
		return
	case r.Held && !sp.dragging.Peek():
		sp.dragging.Set(true)
		sp.want = shown
	case !r.Held:
		sp.dragging.Set(false)
	}
	if r.Delta == 0 || sp.total() <= 0 {
		return
	}
	want := shown + r.Delta
	if sp.dragging.Peek() {
		sp.want += r.Delta
		want = sp.want
	}
	sp.drag(want)
}

func (sp *splitter) drag(want float32) {
	firstMin, secondMin := sp.o.mins()
	total := sp.total()
	hide := false
	switch sp.o.Snap {
	case SnapFirst:
		hide = want < firstMin/2
	case SnapSecond:
		hide = total-want < secondMin/2
	}
	if hide {
		sp.setHidden(true)
		return
	}
	v := fitPane(want, total, firstMin, secondMin)
	if sp.o.Percent {
		v = v * fullPercent / total
	}
	sp.set(v)
}

func (sp *splitter) set(v float32) {
	sp.setHidden(false)
	sp.size.Set(v)
}

func (sp *splitter) setHidden(hide bool) {
	if sp.o.Hidden != nil && sp.o.Snap != SnapNone {
		sp.o.Hidden.Set(hide)
	}
}
