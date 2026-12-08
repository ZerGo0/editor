package multidiff

import (
	"strconv"

	"github.com/ZerGo0/editor/internal/design/filediff"
	"github.com/egoist/mygo/ui"
)

type item struct {
	key   string
	kind  rowKind
	entry int
	file  *File
	gen   uint64
}

func (v *View) items() []item {
	rows := v.currentRows()
	out := make([]item, len(rows))
	for i, rw := range rows {
		e := &v.entries[rw.entry]
		switch rw.kind {
		case rowSection:
			out[i] = item{key: "s:" + strconv.Itoa(rw.entry) + e.Key, kind: rowSection, entry: rw.entry, gen: v.gen}
		case rowHeader:
			out[i] = item{key: "h:" + e.Key, kind: rowHeader, entry: -1, file: v.files[e.Key], gen: v.gen}
		default:
			out[i] = item{key: "b:" + e.Key, kind: rowBody, entry: -1, file: v.files[e.Key]}
		}
	}
	return out
}

func (v *View) stack(o Options) {
	l := ui.List(v.items, func(it item) string { return it.key }, func(it item, r ui.ListRow) {
		r.Element().Role(ui.RoleNone)
		v.row(it, o)
	}).
		Header(func(it item) bool { return it.kind != rowBody }).
		EstimatedRowHeight(filediff.Height()).
		Label(diffsLabelPrefix + o.Label).
		Style(growShape)
	l.TrackScroll(v.scroll)
	v.list = l
	ui.OnCleanup(func() {
		if v.list == l {
			v.list = nil
		}
	})
	sync := func() {
		if l.Valid() {
			first, _ := l.Visible()
			v.updateTop(first)
		}
	}
	ui.Watch(func() [2]float32 { return [2]float32{v.scroll.Y(), v.scroll.MaxY()} }, func(_, _ [2]float32) { sync() })
	ui.Watch(v.rev.Get, func(_, _ uint64) { v.later(sync) })
}

func (v *View) row(it item, o Options) {
	switch it.kind {
	case rowSection:
		v.entries[it.entry].Section()
	case rowHeader:
		v.header(it.file, o)
	default:
		v.body(it.file, o)
	}
}
