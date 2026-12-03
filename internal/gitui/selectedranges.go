package gitui

import (
	"context"
	"slices"

	"github.com/ZerGo0/editor/internal/multidiff"
	"github.com/egoist/mygo/ui/editor"
)

const (
	noChangesInSelection = "The selection range does not contain any changes."
	noHunkAtCursor       = "No hunk found at cursor position."
)

type lineSpan struct {
	first, last int
}

type rangeTarget struct {
	rel  string
	path string
	base *editor.Buffer
	cur  *editor.Buffer
	sel  []lineSpan
	st   *editor.State
	tab  *diffTab
}

func selectionSpans(st *editor.State) []lineSpan {
	b := st.Buffer
	spans := make([]lineSpan, 0, len(st.Selections()))
	for _, s := range st.Selections() {
		spans = append(spans, lineSpan{b.Pos(s.Start()).Line, b.Pos(s.End()).Line})
	}
	return spans
}

func diffSpans(d *editor.DiffState) []lineSpan {
	if r, ok := d.SelectedLines(); ok && r.Side == editor.DiffNew {
		return []lineSpan{{r.Start, r.End}}
	}
	line := multidiff.NewSideLine(d)
	return []lineSpan{{line, line}}
}

func (g *Git) fileTarget() (rangeTarget, bool) {
	st, path, d, ok := g.quickDiff()
	if !ok {
		return rangeTarget{}, false
	}
	rel, ok := g.paths.rel(path)
	return rangeTarget{rel: rel, path: path, base: d.Old, cur: d.New, sel: selectionSpans(st), st: st}, ok
}

func (g *Git) diffTarget(kind diffKind) (rangeTarget, bool) {
	t, ok := g.tabs[g.activeView()]
	if !ok || t.src.kind != kind || t.state == nil || t.engine == nil || t.engine.Filtered() {
		return rangeTarget{}, false
	}
	return rangeTarget{rel: t.src.path, path: t.abs(), base: t.state.Old, cur: t.state.New, sel: diffSpans(t.state), tab: t}, true
}

func (g *Git) workingTreeTarget() (rangeTarget, bool) {
	if t, ok := g.diffTarget(diffWorkTree); ok {
		return t, ok
	}
	if _, ok := g.tabs[g.activeView()]; ok {
		return rangeTarget{}, false
	}
	return g.fileTarget()
}

func (t rangeTarget) hunks() []editor.DiffHunk {
	d := &editor.DiffState{Old: t.base, New: t.cur}
	return d.Hunks()
}

func (t rangeTarget) done() func() {
	if t.tab != nil {
		return t.tab.load
	}
	return nil
}

func touches(h editor.DiffHunk, s lineSpan) bool {
	if h.NewStart == h.NewEnd {
		return s.first <= h.NewStart && s.last >= h.NewStart-1
	}
	return s.first < h.NewEnd && s.last >= h.NewStart
}

func intersectHunk(h editor.DiffHunk, s lineSpan) (editor.DiffHunk, bool) {
	if !touches(h, s) {
		return h, false
	}
	if h.NewStart == h.NewEnd {
		return h, true
	}
	first, end := max(s.first, h.NewStart), min(s.last+1, h.NewEnd)
	out := editor.DiffHunk{OldStart: h.OldStart, OldEnd: h.OldEnd, NewStart: first, NewEnd: end}
	if h.OldEnd-h.OldStart == h.NewEnd-h.NewStart {
		delta := first - h.NewStart
		out.OldStart, out.OldEnd = h.OldStart+delta, h.OldStart+delta+end-first
	}
	return out, true
}

func selectedHunks(hunks []editor.DiffHunk, spans []lineSpan) []editor.DiffHunk {
	var out []editor.DiffHunk
	for _, h := range hunks {
		for _, s := range spans {
			if part, ok := intersectHunk(h, s); ok {
				out = append(out, part)
				break
			}
		}
	}
	return out
}

func invertHunks(hunks []editor.DiffHunk) []editor.DiffHunk {
	out := make([]editor.DiffHunk, len(hunks))
	for i, h := range hunks {
		out[i] = editor.DiffHunk{OldStart: h.NewStart, OldEnd: h.NewEnd, NewStart: h.OldStart, NewEnd: h.OldEnd}
	}
	return out
}

func (g *Git) stageHunks(rel string, index, cur *editor.Buffer, hunks []editor.DiffHunk, done func()) {
	g.applyText("Stage", rel, index.String(), applyHunks(index, cur, hunks), true, done)
}

func (g *Git) applyText(title, rel, from, to string, cached bool, done func()) {
	patch := textPatch(rel, from, to)
	if patch == nil {
		return
	}
	g.doSimple(title, func(ctx context.Context, r repo) error {
		return r.Apply(ctx, patch, cached, false)
	}, done)
}

func (g *Git) stageSelectedRanges() {
	t, ok := g.workingTreeTarget()
	if !ok {
		return
	}
	g.stageSelection(t)
}

func (g *Git) diffStageSelection() {
	if t, ok := g.diffTarget(diffWorkTree); ok {
		g.stageSelection(t)
	}
}

func (g *Git) stageSelection(t rangeTarget) {
	selected := selectedHunks(t.hunks(), t.sel)
	if len(selected) == 0 {
		g.h.Notify(noChangesInSelection)
		return
	}
	g.stageHunks(t.rel, t.base, t.cur, selected, t.done())
}

func (g *Git) diffStageHunk() {
	t, ok := g.workingTreeTarget()
	if !ok {
		return
	}
	hunks := t.hunks()
	i := hunkAt(hunks, t.sel[len(t.sel)-1].last)
	if i < 0 {
		g.h.Notify(noHunkAtCursor)
		return
	}
	g.stageHunks(t.rel, t.base, t.cur, hunks[i:i+1], t.done())
}

func (g *Git) unstageSelectedRanges() {
	t, ok := g.diffTarget(diffStaged)
	if !ok {
		return
	}
	selected := selectedHunks(t.hunks(), t.sel)
	if len(selected) == 0 {
		g.h.Notify(noChangesInSelection)
		return
	}
	g.applyText("Unstage", t.rel, t.cur.String(), applyHunks(t.cur, t.base, invertHunks(selected)), true, t.done())
}

func (g *Git) revertSelectedRanges() {
	t, ok := g.workingTreeTarget()
	if !ok {
		return
	}
	var selected []editor.DiffHunk
	for _, h := range t.hunks() {
		if slices.ContainsFunc(t.sel, func(s lineSpan) bool { return touches(h, s) }) {
			selected = append(selected, h)
		}
	}
	if len(selected) == 0 {
		g.h.Notify(noChangesInSelection)
		return
	}
	if t.tab != nil && !t.tab.live {
		g.applyText("Revert", t.rel, t.cur.String(), applyHunks(t.cur, t.base, invertHunks(selected)), false, t.done())
		return
	}
	var sels []editor.Selection
	if t.st != nil {
		sels = t.st.Selections()
	}
	for _, h := range slices.Backward(selected) {
		rollbackHunk(t.cur, t.base, h)
	}
	if t.st != nil {
		n := t.cur.Len()
		for i := range sels {
			sels[i] = editor.Selection{Anchor: min(sels[i].Anchor, n), Head: min(sels[i].Head, n)}
		}
		t.st.SetSelections(sels...)
	}
	g.h.SaveFiles([]string{t.path})
}
