package multidiff

import (
	"github.com/ZerGo0/editor/internal/design/token"
	"github.com/egoist/mygo/ui"
	"github.com/egoist/mygo/ui/editor"
)

const selectionBarLabel = "Selection Actions"

type TextSelection struct {
	Side       editor.DiffSide
	Start, End int
}

type selectionTrack struct {
	on           bool
	side         editor.DiffSide
	anchor, head int
	x, y         float32
}

func (t *selectionTrack) follow(el ui.Element, d *editor.DiffState) {
	cursor, side := d.Cursor(), d.ActiveSide()
	x, y, over := el.PointerPosition()
	dragged := over && (x != t.x || y != t.y)
	switch {
	case el.PressedInside():
		*t = selectionTrack{on: true, side: side, anchor: cursor, head: cursor}
	case !t.on || cursor == t.head:
	case side == t.side && dragged:
		t.head = cursor
	default:
		t.on = false
	}
	if over {
		t.x, t.y = x, y
	}
}

func (t *selectionTrack) selection() (TextSelection, bool) {
	if !t.on || t.anchor == t.head {
		return TextSelection{}, false
	}
	return TextSelection{Side: t.side, Start: min(t.anchor, t.head), End: max(t.anchor, t.head)}, true
}

func (v *View) selectionBar(c *ui.Context, e *Entry, f *File, d *editor.DiffState, diff ui.Element) {
	if e.SelectionActions == nil {
		return
	}
	f.sel.follow(diff, d)
	s, ok := f.sel.selection()
	buf := d.New
	if s.Side == editor.DiffOld {
		buf = d.Old
	}
	if !ok || buf == nil || s.End > buf.Len() {
		return
	}
	line := buf.Pos(s.End).Line
	top := d.LineTop(s.Side, line)
	if line+1 < buf.LineCount() {
		top = d.LineTop(s.Side, line+1)
	}
	p := token.Of(c)
	bar := ui.Row(c.Key("selection-bar")).Absolute().Top(float32(top)).Gap(token.GapTight.Px()).Padding(token.PadPopover.Px()).
		Background(p.Layer.Widget).Border(token.BorderWidth.Px(), p.Border.Widget).Radius(token.RadiusPopover.Px()).
		Role(ui.RoleToolbar).Label(selectionBarLabel)
	if s.Side == editor.DiffOld && d.Layout == editor.DiffSplit {
		bar.Left(token.PadPanel.Px())
	} else {
		bar.Right(token.PadPanel.Px())
	}
	token.ElevationPopover.Apply(bar, p)
	bar.Children(func() {
		if e.SelectionActions(c, d, s) {
			f.sel.on = false
		}
	})
}
