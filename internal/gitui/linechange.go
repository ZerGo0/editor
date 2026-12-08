package gitui

import (
	"fmt"

	"github.com/ZerGo0/editor/internal/design"
	"github.com/ZerGo0/editor/internal/design/action"
	"github.com/ZerGo0/editor/internal/design/token"
	"github.com/ZerGo0/editor/internal/icons"
	"github.com/ZerGo0/editor/internal/plural"
	"github.com/egoist/mygo/style"
	"github.com/egoist/mygo/ui"
	"github.com/egoist/mygo/ui/editor"
)

const (
	showNextChangeCommand     = "editor.action.dirtydiff.next"
	showPreviousChangeCommand = "editor.action.dirtydiff.previous"
	workingTreeChangesLabel   = "Git Local Changes (Working Tree)"
)

type changeState struct {
	open  *ui.Signal[bool]
	index *ui.Signal[int]
	rev   *ui.Signal[int]
	path  string
	st    *editor.State
	diff  *editor.DiffState
}

func newChangeState() changeState {
	return changeState{open: ui.NewSignal(false), index: ui.NewSignal(0), rev: ui.NewSignal(0)}
}

func (s *changeState) hunk() (editor.DiffHunk, bool) {
	hunks := s.diff.Hunks()
	i := s.index.Get()
	if i < 0 || i >= len(hunks) {
		return editor.DiffHunk{}, false
	}
	return hunks[i], true
}

func hunkAt(hunks []editor.DiffHunk, line int) int {
	for i, h := range hunks {
		if line >= h.NewStart && line < h.NewEnd {
			return i
		}
		if h.NewStart == h.NewEnd && (line == h.NewStart || line == h.NewStart-1) {
			return i
		}
	}
	return -1
}

func lineOffset(b *editor.Buffer, line int) int {
	if line >= b.LineCount() {
		return b.Len()
	}
	return b.Offset(editor.Pos{Line: line})
}

func (g *Git) quickDiff() (*editor.State, string, *editor.DiffState, bool) {
	path := g.h.ActivePath()
	st := g.h.ActiveEditor()
	if !g.ready() || st == nil || st.Buffer == nil || path == "" {
		return nil, "", nil, false
	}
	base := g.Base(path)
	if base == nil {
		return nil, "", nil, false
	}
	return st, path, &editor.DiffState{Old: base, New: st.Buffer, Layout: editor.DiffUnified}, true
}

func (g *Git) showChange() {
	st, path, d, ok := g.quickDiff()
	if !ok {
		return
	}
	if i := hunkAt(d.Hunks(), st.CursorPos().Line); i >= 0 {
		g.openChange(st, path, d, i)
	}
}

func (g *Git) stepChange(delta int) {
	if s := &g.change; s.open.Peek() {
		if n := len(s.diff.Hunks()); n > 0 {
			g.openChange(s.st, s.path, s.diff, (s.index.Peek()+delta+n)%n)
		}
		return
	}
	st, path, d, ok := g.quickDiff()
	if !ok {
		return
	}
	if i := closestChange(d.Hunks(), st.CursorPos().Line, delta); i >= 0 {
		g.openChange(st, path, d, i)
	}
}

func closestChange(hunks []editor.DiffHunk, line, delta int) int {
	if len(hunks) == 0 {
		return -1
	}
	if delta > 0 {
		for i, h := range hunks {
			if h.NewStart > line {
				return i
			}
		}
		return 0
	}
	for i := len(hunks) - 1; i >= 0; i-- {
		if hunks[i].NewStart < line {
			return i
		}
	}
	return len(hunks) - 1
}

func (g *Git) openChange(st *editor.State, path string, d *editor.DiffState, i int) {
	d.GoToHunk(i)
	st.GoTo(editor.Pos{Line: d.Hunks()[i].NewStart})
	s := &g.change
	fresh := !s.open.Peek() || s.diff != d
	s.path, s.st, s.diff = path, st, d
	s.index.Set(i)
	if fresh {
		s.rev.Set(s.rev.Peek() + 1)
	}
	s.open.Set(true)
}

func rollbackHunk(buf, base *editor.Buffer, h editor.DiffHunk) {
	old := base.Slice(lineOffset(base, h.OldStart), lineOffset(base, h.OldEnd))
	buf.Edit(editor.Edit{Start: lineOffset(buf, h.NewStart), End: lineOffset(buf, h.NewEnd), Text: old})
}

func (g *Git) revertChange(s *changeState, h editor.DiffHunk) {
	rollbackHunk(s.st.Buffer, s.diff.Old, h)
	g.h.SaveFiles([]string{s.path})
	s.st.GoTo(editor.Pos{Line: h.NewStart})
	s.open.Set(false)
}

func (g *Git) stageChange(s *changeState, h editor.DiffHunk) {
	if rel, ok := g.paths.rel(s.path); ok {
		g.stageHunks(rel, s.diff.Old, s.st.Buffer, []editor.DiffHunk{h}, nil)
	}
	s.st.GoTo(editor.Pos{Line: h.NewStart})
	s.open.Set(false)
}

func changeDetail(i, n int) string {
	return fmt.Sprintf("%s - %d of %s", workingTreeChangesLabel, i+1, plural.Count(n, "change", "changes"))
}

func (g *Git) changePopup() {
	s := &g.change
	g.closeWhenUnavailable(s.open)
	ui.Watch(func() bool { return s.open.Get() && s.index.Get() >= len(s.diff.Hunks()) }, func(stale, _ bool) {
		if stale {
			s.open.Set(false)
		}
	})
	ui.Show(s.open, func() {
		ui.Overlay(func() {
			ui.Column().Style(style.Position(style.Absolute), style.Left(token.Space0.Px()), style.Top(token.Space0.Px()), style.Right(token.Space0.Px()), style.Bottom(token.Space0.Px()), style.Align(style.Center)).Modal().
				OverlayShortcut(0, ui.KeyEscape, func() { s.open.Set(false) }).
				Children(func() { ui.DynamicOn(s.rev.Get, func(int) { g.changePanel() }) })
		})
	})
}

func (g *Git) changePanel() {
	c := ui.Current()
	s := &g.change
	p := token.Of()
	name, _ := splitPath(s.path)
	noHunk := func() bool { _, ok := s.hunk(); return !ok }
	withHunk := func(fn func(h editor.DiffHunk)) func() {
		return func() {
			if h, ok := s.hunk(); ok {
				fn(h)
			}
		}
	}
	panel := ui.Column().Style(style.Margin(token.TitleBarHeight.Px()+token.OffsetQuickOpen.Px(), token.Space0.Px(), token.Space0.Px(), token.Space0.Px()), style.Width(token.DialogWidthWide.Px()), style.Padding(token.PadPopover.Px()), style.Gap(token.GapStack.Px()), style.Background(p.Layer.Widget), style.Radius(token.RadiusPopover.Px()), style.BorderWidth(token.BorderWidth.Px()), style.BorderColor(p.Border.Widget), style.ZIndex(token.LayerPopover.Z())).Role(ui.RoleDialog).Label(name)
	token.ElevationPopover.Apply(panel, p)
	panel.OnPressOutside(func() { s.open.Set(false) })
	panel.Children(func() {
		ui.Row().Style(style.Width(style.Fill), style.Gap(token.GapTight.Px()), style.Align(style.Center)).Children(func() {
			token.TextStrong.Apply(ui.Text(name)).Style(style.TextColor(p.Text.Primary), style.SingleLine(true), style.Shrink(0))
			secondary(func() string { return changeDetail(s.index.Get(), len(s.diff.Hunks())) }).Style(style.SingleLine(true), style.Shrink(1), style.MinWidth(0))
			design.Spacer()
			iconButton("Copy Old Text", icons.Copy, func() bool { h, ok := s.hunk(); return !ok || h.OldStart == h.OldEnd }, withHunk(func(h editor.DiffHunk) {
				c.WriteClipboard(s.diff.Old.Slice(lineOffset(s.diff.Old, h.OldStart), lineOffset(s.diff.Old, h.OldEnd)))
			}))
			iconButton("Show Diff", icons.Preview, nil, func() {
				s.open.Set(false)
				if rel, ok := g.paths.rel(s.path); ok {
					g.openDiff(diffWorkTree, rel)
				}
			})
			busy := func() bool { return noHunk() || g.isBusy() }
			iconButton("Revert Change", icons.Undo, busy, withHunk(func(h editor.DiffHunk) { g.revertChange(s, h) }))
			iconButton("Stage Change", icons.Plus, busy, withHunk(func(h editor.DiffHunk) { g.stageChange(s, h) }))
			action.CommandIconButton(icons.ChevronDown, showNextChangeCommand)
			action.CommandIconButton(icons.ChevronUp, showPreviousChangeCommand)
			iconButton("Close", icons.Close, nil, func() { s.open.Set(false) })
		})
		ui.DynamicOn(s.index.Get, func(int) {
			g.h.ConfigureDiff(s.diff, s.path)
			editor.DiffView(s.diff).Style(style.Width(style.Fill), style.Height(token.PeekHeight.Px()))
		})
	})
}
