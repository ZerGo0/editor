package chrome

import (
	"strings"

	"github.com/ZerGo0/editor/internal/design/action"
	"github.com/ZerGo0/editor/internal/design/list"
	"github.com/ZerGo0/editor/internal/design/token"
	"github.com/ZerGo0/editor/internal/icons"
	s "github.com/egoist/mygo/style"
	"github.com/egoist/mygo/ui"
)

const (
	closeLabel      = "Close"
	openedLabel     = "Show Opened Editors"
	unpinLabel      = "Unpin"
	dirtyLabel      = "Unsaved changes"
	readOnlyText    = "Read-only"
	deletedText     = "(deleted)"
	deletedLabel    = "Deleted from disk"
	accessSeparator = ", "
	primaryButton   = 0
	middleButton    = 2
	doubleClick     = 2
	noTab           = -1
)

type DropMark int

const (
	DropNone DropMark = iota
	DropBefore
	DropAfter
)

type endMark int

const (
	endNone endMark = iota
	endDot
	endPinnedDot
	endUnpin
	endPin
	endClose
)

var (
	stripShape = s.Of(s.Width(s.Fill), s.Height(token.TabHeight.Px()), s.NoShrink(true), s.Padding(token.TabStripInset.Px(), 0, 0, token.GapInline.Px()),
		s.Align(s.Center))
	stripScrollShape  = s.Of(s.Direction(s.Horizontal), s.Overflow(s.ScrollX), s.Shrink(1), s.MinWidth(0), s.Height(s.Fill))
	stripListShape    = s.Of(s.Height(s.Fill), s.Align(s.Center), s.Gap(token.GapTight.Px()))
	stripActionsShape = s.Of(s.Height(s.Fill), s.Padding(0, token.GapInline.Px()))
	restShape         = s.Of(s.Grow(1), s.Height(s.Fill), s.MinWidth(token.TabMinWidth.Px()/2))
	tabShape          = s.Of(s.Height(token.ControlHeight.Px()), s.MinWidth(token.TabMinWidth.Px()), s.MaxWidth(token.TabMaxWidth.Px()),
		s.Padding(0, token.PadInputEnd.Px(), 0, token.PadControlX.Px()), s.Radius(token.RadiusCard.Px()), s.Gap(token.GapRowIcon.Px()), s.Align(s.Center),
		s.NoShrink(true))
	tabTextShape        = s.Of(token.TextBody.Attr(), s.SingleLine(true), s.MinWidth(0), s.Shrink(1))
	tabDescriptionShape = s.Of(token.TextLabel.Attr(), s.SingleLine(true), s.MinWidth(0), s.Shrink(1))
	iconShape           = s.Of(s.Width(token.IconSize.Px()), s.Height(token.IconSize.Px()), s.NoShrink(true))
	smallIconShape      = s.Of(s.Width(token.IconSizeSmall.Px()), s.Height(token.IconSizeSmall.Px()), s.NoShrink(true))
	endSlotShape        = s.Of(s.Width(token.IconButtonSize.Px()), s.Height(token.IconButtonSize.Px()), s.Align(s.Center), s.Justify(s.Center), s.NoShrink(true))
	endLayerShape       = s.Of(s.Position(s.Absolute), s.Left(0), s.Top(0), s.Right(0), s.Bottom(0), s.Align(s.Center), s.Justify(s.Center))
	dirtyDotShape       = s.Of(s.Width(token.DirtyDotSize.Px()), s.Height(token.DirtyDotSize.Px()), s.Radius(token.RadiusPill.Px()))
	pinnedDotShape      = s.Of(s.Position(s.Absolute), s.Right(token.GapInline.Px()), s.Bottom(token.GapInline.Px()), s.Width(token.PinnedDirtyDotSize.Px()),
		s.Height(token.PinnedDirtyDotSize.Px()), s.Radius(token.RadiusPill.Px()))
	dropMarkShape = s.Of(s.Position(s.Absolute), s.Top(token.GapInline.Px()), s.Bottom(token.GapInline.Px()), s.Width(token.Stroke2.Px()))
	shownOnHover  = s.Of(s.Invisible(true), s.GroupHover(s.Invisible(false)))
	hiddenOnHover = s.GroupHover(s.Invisible(true))
)

type tabRenderer struct {
	p        *token.Palette
	o        TabStripOptions
	selected *ui.Signal[int]
	tabs     *ui.Memo[[]Tab]
}

type Tab struct {
	Label       string
	Description string
	Tooltip     string
	Icon        *ui.SVG
	Leading     func()
	Git         token.GitStatus
	Dirty       bool
	Preview     bool
	Pinned      bool
	ReadOnly    bool
	Deleted     bool
}

type TabStripOptions struct {
	Label              string
	OnClose            func(i int)
	Menu               func(i int, m *ui.Menu)
	Actions            func()
	OnSelect           func(i int)
	OnUnpin            func(i int)
	OnAuxClick         func(i int)
	OnDoubleClick      func(i int)
	Drag               func(i int) any
	Drop               func(at int, target ui.Element) func() DropMark
	EmptyMenu          func(m *ui.Menu)
	OnEmptyDoubleClick func()
}

func DropSide(target ui.Element, at ui.Point) DropMark {
	if b := target.Bounds(); at.X > b.X+b.W/2 {
		return DropAfter
	}
	return DropBefore
}

func TabStrip(selected *ui.Signal[int], tabs func() []Tab, o TabStripOptions) ui.Element {
	p := token.Of()
	r := tabRenderer{p: p, o: o, selected: selected, tabs: ui.NewMemoFunc(tabs, nil)}
	count := func() int { return len(r.tabs.Get()) }
	l := newTabList(selected, true)
	scroll := ui.NewScrollState()
	strip := ui.Row().Key("tab-strip:"+o.Label).Style(stripShape, s.Background(p.Layer.TabBar))
	strip.Children(func() {
		ui.ScrollView().Style(stripScrollShape).TrackScroll(scroll).OnScroll(wheel(scroll)).Children(func() {
			ui.DynamicOn(count, func(n int) {
				l.mount(n, o.OnSelect, func(list ui.Element) { list.Style(stripListShape).Label(o.Label) }, r.item)
			})
		})
		ui.DynamicOn(count, r.rest)
		ui.Show(func() bool { return scroll.MaxX() > 0 }, func() {
			action.MenuIconButton(icons.ChevronDown, openedLabel, action.IconOptions{ID: "opened-editors"}, r.openedMenu)
		})
		if o.Actions != nil {
			action.Toolbar(o.Label).Style(stripActionsShape).Children(o.Actions)
		}
	})
	return strip
}

func wheel(scroll *ui.ScrollState) func(ui.ScrollEvent) bool {
	var x float32
	ui.Watch(scroll.X, func(at, _ float32) { x = at })
	return func(ev ui.ScrollEvent) bool {
		if ev.DY == 0 || ev.DX != 0 || ev.Mods != 0 {
			return false
		}
		x = max(0, min(x+ev.DY, scroll.MaxX()))
		scroll.ScrollTo(x, 0)
		return true
	}
}

func (r tabRenderer) rest(n int) {
	o := r.o
	rest := ui.Box().Key("rest").Style(restShape)
	if o.Drop != nil {
		mark := o.Drop(n, rest)
		rest.Children(func() { dropMark(r.p, mark) })
	}
	if o.EmptyMenu != nil {
		rest.ContextMenu(o.EmptyMenu)
	}
	if o.OnEmptyDoubleClick != nil {
		rest.OnPointer(func(ev ui.PointerEvent) {
			if doubleClicked(ev) {
				o.OnEmptyDoubleClick()
			}
		})
	}
}

func (r tabRenderer) openedMenu(m *ui.Menu) {
	for i, t := range r.tabs.Peek() {
		m.Item(t.Label).Radio(i == r.selected.Peek()).OnClick(func() {
			if r.o.OnSelect != nil {
				r.selected.Set(i)
				r.o.OnSelect(i)
			}
		})
	}
}

func dropMark(p *token.Palette, mark func() DropMark) {
	ui.DynamicOn(mark, func(m DropMark) {
		if m == DropNone {
			return
		}
		side := s.Left(0)
		if m == DropAfter {
			side = s.Right(0)
		}
		ui.Box().Style(dropMarkShape, side, s.Background(p.Accent.Base)).PassThrough(true)
	})
}

func doubleClicked(ev ui.PointerEvent) bool {
	return ev.Kind == ui.PointerPress && ev.Button == primaryButton && ev.Clicks == doubleClick
}

func (r tabRenderer) item(tab ui.Element, i int) {
	p, o := r.p, r.o
	at := func() Tab { return itemAt(r.tabs, i) }
	shown := ui.NewMemoFunc(at, sameTab)
	active := func() bool { return r.selected.Get() == i }
	idle := s.Hover(s.Background(p.List.Hover), list.Outline(p.List.HoverOutline))
	chosen := s.Of(s.Background(p.List.InactiveSelection), list.Outline(p.List.SelectionOutline))
	tab.Group().Style(tabShape, s.Dynamic(func() s.Attr {
		if active() {
			return chosen
		}
		return idle
	}), s.TextColor(func() s.Color { return r.textColor(at(), active()) })).
		Label(func() string { return at().accessName() }).FocusRingOffset(-token.FocusRingWidth.Px())
	action.Tooltip(tab, func() string { return at().Tooltip })
	if o.Menu != nil {
		tab.ContextMenu(func(m *ui.Menu) { o.Menu(i, m) })
	}
	if o.Drag != nil {
		tab.DragFrom(func() any { return o.Drag(i) })
	}
	r.clicks(tab, i)
	tab.Children(func() {
		if o.Drop != nil {
			dropMark(p, o.Drop(i, tab))
		}
		ui.Dynamic(func() {
			t := shown.Get()
			ui.Untrack(func() struct{} {
				r.content(t, i)
				return struct{}{}
			})
		})
	})
}

func (r tabRenderer) textColor(t Tab, active bool) s.Color {
	switch {
	case t.Git != token.GitNone:
		return r.p.GitColor(t.Git)
	case active:
		return r.p.Tab.ActiveText
	}
	return r.p.Tab.InactiveText
}

func releasedInside(tab ui.Element, ev ui.PointerEvent) bool {
	b := tab.Bounds()
	return ev.X >= 0 && ev.Y >= 0 && ev.X < b.W && ev.Y < b.H
}

func (r tabRenderer) clicks(tab ui.Element, i int) {
	o := r.o
	if o.OnAuxClick == nil && o.OnDoubleClick == nil && o.OnSelect == nil {
		return
	}
	aux := false
	tab.OnPointer(func(ev ui.PointerEvent) {
		switch {
		case doubleClicked(ev) && o.OnDoubleClick != nil:
			o.OnDoubleClick(i)
		case ev.Kind == ui.PointerPress && ev.Button == middleButton:
			aux = true
		case ev.Kind == ui.PointerRelease && ev.Button == primaryButton && o.OnSelect != nil && r.selected.Peek() == i && releasedInside(tab, ev):
			o.OnSelect(i)
		case ev.Kind == ui.PointerRelease && ev.Button == middleButton:
			if aux && o.OnAuxClick != nil && releasedInside(tab, ev) {
				o.OnAuxClick(i)
			}
			aux = false
		case ev.Kind == ui.PointerCancel:
			aux = false
		}
	})
}

func (r tabRenderer) content(t Tab, i int) {
	p := r.p
	switch {
	case t.Leading != nil:
		t.Leading()
	case t.Icon != nil:
		ui.Icon(t.Icon).Style(iconShape, s.TextColor(p.Icon)).AccessHidden(true)
	}
	ui.Text(t.Label).Style(tabTextShape, s.Italic(t.Preview), s.Strikethrough(t.Deleted)).AccessHidden(true)
	description := t.Description
	if t.Deleted {
		description = strings.TrimSpace(description + " " + deletedText)
	}
	if description != "" {
		ui.Text(description).Style(tabDescriptionShape, s.TextColor(p.Text.Secondary)).AccessHidden(true)
	}
	if t.ReadOnly {
		ui.Icon(icons.Lock).Style(smallIconShape, s.TextColor(p.Icon)).AccessHidden(true)
	}
	ui.Box().Style(endSlotShape).Children(func() {
		ui.DynamicOn(func() bool { return r.selected.Get() == i }, func(active bool) { r.end(t, i, active) })
	})
}

func sameTab(a, b Tab) bool {
	return a.Label == b.Label && a.Description == b.Description && a.Tooltip == b.Tooltip && a.Icon == b.Icon && (a.Leading == nil) == (b.Leading == nil) &&
		a.Git == b.Git && a.Dirty == b.Dirty && a.Preview == b.Preview && a.Pinned == b.Pinned && a.ReadOnly == b.ReadOnly && a.Deleted == b.Deleted
}

func (t Tab) accessName() string {
	parts := []string{t.Label}
	if t.Description != "" {
		parts = append(parts, t.Description)
	}
	if t.Dirty {
		parts = append(parts, dirtyLabel)
	}
	if t.Deleted {
		parts = append(parts, deletedLabel)
	}
	if t.ReadOnly {
		parts = append(parts, readOnlyText)
	}
	return strings.Join(parts, accessSeparator)
}

func (r tabRenderer) endMark(t Tab, active, pointed bool) endMark {
	switch {
	case t.Dirty && t.Pinned && !pointed:
		return endPinnedDot
	case t.Dirty && !pointed:
		return endDot
	case t.Pinned && r.o.OnUnpin != nil:
		return endUnpin
	case t.Pinned:
		return endPin
	case pointed || active:
		return endClose
	}
	return endNone
}

func (r tabRenderer) end(t Tab, i int, active bool) {
	idle, hovered := r.endMark(t, active, false), r.endMark(t, active, true)
	if idle == hovered {
		r.mark(idle, t, i)
		return
	}
	ui.Box().Style(endLayerShape, hiddenOnHover).Children(func() { r.mark(idle, t, i) })
	ui.Box().Style(endLayerShape, shownOnHover).Children(func() { r.mark(hovered, t, i) })
}

func (r tabRenderer) mark(m endMark, t Tab, i int) {
	p, o := r.p, r.o
	switch m {
	case endPinnedDot:
		ui.Icon(icons.Pin).Style(smallIconShape, s.TextColor(p.Icon)).AccessHidden(true)
		ui.Box().Style(pinnedDotShape, s.Background(p.Text.Primary)).AccessHidden(true)
	case endDot:
		ui.Box().Style(dirtyDotShape, s.Background(p.Text.Primary)).AccessHidden(true)
	case endUnpin:
		action.IconButton(icons.Pin, unpinLabel+" "+t.Label, action.IconOptions{Tooltip: unpinLabel}).OnClick(func() { o.OnUnpin(i) })
	case endPin:
		ui.Icon(icons.Pin).Style(smallIconShape, s.TextColor(p.Icon)).AccessHidden(true)
	case endClose:
		action.IconButton(icons.Close, closeLabel+" "+t.Label, action.IconOptions{Tooltip: closeLabel}).OnClick(func() {
			if o.OnClose != nil {
				o.OnClose(i)
			}
		})
	}
}
