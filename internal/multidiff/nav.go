package multidiff

import (
	"slices"

	"github.com/ZerGo0/editor/internal/design/filediff"
	"github.com/ZerGo0/editor/internal/design/token"
	s "github.com/egoist/mygo/style"
	"github.com/egoist/mygo/ui"
	"github.com/egoist/mygo/ui/editor"
)

const (
	lastHunk  = -2
	startEdge = -1
)

type navTarget struct {
	key     string
	hunk    int
	pending bool
	delta   int
}

func (v *View) hunkCount(i int) int {
	f := v.files[v.entries[i].Key]
	if f != nil && (f.media != nil || f.err != nil || f.entry.noted()) {
		return 0
	}
	if f == nil || f.state == nil || f.engine == nil || f.entry.Patch == nil && !f.engine.Ready() {
		return CountUnknown
	}
	return len(f.state.Hunks())
}

func edgeOf(delta int) int {
	if delta < 0 {
		return lastHunk
	}
	return startEdge
}

func (v *View) cursor(order []int, delta int) (pos, hunk int) {
	if nav := v.nav.Peek(); nav.key != "" {
		if p := v.position(order, nav.key); p >= 0 {
			return p, nav.hunk
		}
	}
	if p := slices.Index(order, v.top.Peek()); p >= 0 {
		if delta < 0 {
			return p, 0
		}
		return p, startEdge
	}
	return 0, startEdge
}

func (v *View) position(order []int, key string) int {
	return slices.IndexFunc(order, func(i int) bool { return v.entries[i].Key == key })
}

func (v *View) step(delta int) {
	order := v.fileIndexes()
	if len(order) == 0 {
		return
	}
	pos, hunk := v.cursor(order, delta)
	v.advance(order, pos, hunk, delta)
}

func (v *View) advance(order []int, pos, hunk, delta int) {
	for pos >= 0 && pos < len(order) {
		i := order[pos]
		n := v.hunkCount(i)
		if n == CountUnknown {
			target := 0
			if delta < 0 {
				target = lastHunk
			}
			v.aim(i, target, delta)
			return
		}
		if hunk == lastHunk {
			hunk = n
		}
		if next := hunk + delta; next >= 0 && next < n {
			v.aim(i, next, delta)
			return
		}
		pos += delta
		hunk = edgeOf(delta)
	}
}

func (v *View) aim(entry, hunk, delta int) {
	e := &v.entries[entry]
	v.focus.caret = ""
	if !v.isOpen(e) {
		v.setOpen(e, true)
	}
	v.nav.Set(navTarget{key: e.Key, hunk: hunk, pending: true, delta: delta})
	if f := v.files[e.Key]; f != nil && f.mark != nil {
		return
	}
	key := e.Key
	v.later(func() {
		v.currentRows()
		if i, ok := v.headerRow[key]; ok && v.list != nil && v.list.Valid() {
			v.list.ScrollTo(i, s.Start)
		}
	})
}

func (v *View) stepFile(delta int) {
	order := v.fileIndexes()
	pos := slices.Index(order, v.top.Peek())
	if pos < 0 || pos+delta < 0 || pos+delta >= len(order) {
		return
	}
	v.nav.Set(navTarget{})
	v.Reveal(v.entries[order[pos+delta]].Key)
}

func (v *View) hasFile(delta int) bool {
	order := v.fileIndexes()
	pos := slices.Index(order, v.top.Get())
	return pos >= 0 && pos+delta >= 0 && pos+delta < len(order)
}

func (v *View) followNav(f *File) {
	ui.Watch(v.nav.Get, func(t, _ navTarget) {
		if t.pending && t.key == f.entry.Key {
			v.later(func() { v.marker(f) })
		}
	})
}

func (v *View) marker(f *File) {
	t := v.nav.Peek()
	if !t.pending || t.key != f.entry.Key || f.state == nil || f.mark == nil {
		return
	}
	hunks := f.state.Hunks()
	if len(hunks) == 0 {
		v.nav.Set(navTarget{key: t.key, hunk: t.hunk, delta: t.delta})
		order := v.fileIndexes()
		v.advance(order, v.position(order, t.key)+t.delta, edgeOf(t.delta), t.delta)
		return
	}
	h := t.hunk
	if h == lastHunk {
		h = len(hunks) - 1
	}
	h = min(max(h, 0), len(hunks)-1)
	v.nav.Set(navTarget{key: t.key, hunk: h, delta: t.delta})
	f.state.GoToHunk(h)
	if v.Focused() {
		f.state.Focus()
	}
	y := f.state.LineTop(editor.DiffNew, hunks[h].NewStart) - float64(filediff.Height())
	f.mark(float32(y), token.BorderWidth.Px(), s.Start)
}
