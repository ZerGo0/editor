package multidiff

import (
	"github.com/ZerGo0/editor/internal/design/token"
	s "github.com/egoist/mygo/style"
	"github.com/egoist/mygo/ui"
	"github.com/egoist/mygo/ui/editor"
)

const selectionBarLabel = "Selection Actions"

var selectionShape = s.Of(s.Position(s.Absolute), s.Gap(token.GapTight.Px()), s.Padding(token.PadPopover.Px()),
	s.BorderWidth(token.BorderWidth.Px()), s.Radius(token.RadiusPopover.Px()))

type TextSelection struct {
	Side       editor.DiffSide
	Start, End int
}

type shownSelection struct {
	sel TextSelection
	ok  bool
}

type selectionTrack struct {
	on           bool
	side         editor.DiffSide
	anchor, head int
	shown        *ui.Signal[shownSelection]
}

func (t *selectionTrack) press(d *editor.DiffState) {
	cursor := d.Cursor()
	t.on, t.side, t.anchor, t.head = true, d.ActiveSide(), cursor, cursor
	t.publish()
}

func (t *selectionTrack) release(d *editor.DiffState) {
	if !t.on {
		return
	}
	if d.ActiveSide() == t.side {
		t.head = d.Cursor()
	} else {
		t.on = false
	}
	t.publish()
}

func (t *selectionTrack) key(d *editor.DiffState) {
	if t.on && (d.ActiveSide() != t.side || d.Cursor() != t.head) {
		t.on = false
		t.publish()
	}
}

func (t *selectionTrack) done() {
	t.on = false
	t.publish()
}

func (t *selectionTrack) publish() {
	sel, ok := t.selection()
	t.shown.Set(shownSelection{sel: sel, ok: ok})
}

func (t *selectionTrack) selection() (TextSelection, bool) {
	if !t.on || t.anchor == t.head {
		return TextSelection{}, false
	}
	return TextSelection{Side: t.side, Start: min(t.anchor, t.head), End: max(t.anchor, t.head)}, true
}

func (v *View) selectionBar(f *File, d *editor.DiffState, diff ui.Element) {
	if f.entry.SelectionActions == nil {
		return
	}
	t := &f.sel
	t.on = false
	ui.OnCleanup(t.done)
	diff.ObserveInput(func(ev ui.InputEvent) {
		switch {
		case ev.Kind == ui.InputPointerDown && ev.Button == 0:
			v.later(func() { t.press(d) })
		case ev.Kind == ui.InputPointerUp && ev.Button == 0 && !ev.Canceled:
			v.later(func() { t.release(d) })
		case ev.Kind == ui.InputKeyDown:
			v.later(func() { t.key(d) })
		}
	})
	ui.DynamicOn(t.shown.Get, func(sh shownSelection) {
		actions := f.entry.SelectionActions
		if !sh.ok || actions == nil {
			return
		}
		sel := sh.sel
		buf := d.New
		if sel.Side == editor.DiffOld {
			buf = d.Old
		}
		if buf == nil || sel.End > buf.Len() {
			return
		}
		line := buf.Pos(sel.End).Line
		top := d.LineTop(sel.Side, line)
		if line+1 < buf.LineCount() {
			top = d.LineTop(sel.Side, line+1)
		}
		p := token.Of()
		edge := s.Right(token.PadPanel.Px())
		if sel.Side == editor.DiffOld && d.Layout == editor.DiffSplit {
			edge = s.Left(token.PadPanel.Px())
		}
		ui.Row().Style(selectionShape, s.Top(float32(top)), edge, s.Background(p.Layer.Widget), s.BorderColor(p.Border.Widget),
			token.ElevationPopover.Attr(p)).Role(ui.RoleToolbar).Label(selectionBarLabel).Children(func() {
			actions(d, sel, t.done)
		})
	})
}
