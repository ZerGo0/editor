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
	open  bool
	path  string
	st    *editor.State
	diff  *editor.DiffState
	index int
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
	if s := &g.change; s.open {
		if n := len(s.diff.Hunks()); n > 0 {
			g.openChange(s.st, s.path, s.diff, (s.index+delta+n)%n)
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
	g.change = changeState{open: true, path: path, st: st, diff: d, index: i}
}

func rollbackHunk(buf, base *editor.Buffer, h editor.DiffHunk) {
	old := base.Slice(lineOffset(base, h.OldStart), lineOffset(base, h.OldEnd))
	buf.Edit(editor.Edit{Start: lineOffset(buf, h.NewStart), End: lineOffset(buf, h.NewEnd), Text: old})
}

func (g *Git) revertChange(s *changeState, h editor.DiffHunk) {
	rollbackHunk(s.st.Buffer, s.diff.Old, h)
	g.h.SaveFiles([]string{s.path})
	s.st.GoTo(editor.Pos{Line: h.NewStart})
	s.open = false
}

func (g *Git) stageChange(s *changeState, h editor.DiffHunk) {
	if rel, ok := g.paths.rel(s.path); ok {
		g.stageHunks(rel, s.diff.Old, s.st.Buffer, []editor.DiffHunk{h}, nil)
	}
	s.st.GoTo(editor.Pos{Line: h.NewStart})
	s.open = false
}

func changeDetail(i, n int) string {
	return fmt.Sprintf("%s - %d of %s", workingTreeChangesLabel, i+1, plural.Count(n, "change", "changes"))
}

func (g *Git) changePopup() {
	c := ui.Current()
	s := &g.change
	if !s.open {
		return
	}
	hunks := s.diff.Hunks()
	if s.index >= len(hunks) {
		s.open = false
		return
	}
	p := token.Of()
	name, _ := splitPath(s.path)
	ui.Overlay(func() {
		// TODO(mygo 1.0): .Left(token.Space0.Px()) became an attribute of a style made once, as the view runs once: if it changes, give the attribute a signal or a function reading signals, s.Left(func() … {…}), or the style s.Dynamic(func() s.Attr {…})
		// TODO(mygo 1.0): .Top(token.Space0.Px()) became an attribute of a style made once, as the view runs once: if it changes, give the attribute a signal or a function reading signals, s.Top(func() … {…}), or the style s.Dynamic(func() s.Attr {…})
		// TODO(mygo 1.0): .Right(token.Space0.Px()) became an attribute of a style made once, as the view runs once: if it changes, give the attribute a signal or a function reading signals, s.Right(func() … {…}), or the style s.Dynamic(func() s.Attr {…})
		// TODO(mygo 1.0): .Bottom(token.Space0.Px()) became an attribute of a style made once, as the view runs once: if it changes, give the attribute a signal or a function reading signals, s.Bottom(func() … {…}), or the style s.Dynamic(func() s.Attr {…})
		back := ui.Column().Style(style.Position(style.Absolute), style.Left(token.Space0.Px()), style.Top(token.Space0.Px()), style.Right(token.Space0.Px()), style.Bottom(token.Space0.Px()), style.Align(style.Center)).Modal()
		back.Children(func() {
			// TODO(mygo 1.0): .Margin(token.TitleBarHeight.Px() + token.OffsetQuickOpen.Px()) became an attribute of a style made once, as the view runs once: if it changes, give the attribute a signal or a function reading signals, s.Margin(func() … {…}), or the style s.Dynamic(func() s.Attr {…})
			// TODO(mygo 1.0): .Width(token.DialogWidthWide.Px()) became an attribute of a style made once, as the view runs once: if it changes, give the attribute a signal or a function reading signals, s.Width(func() … {…}), or the style s.Dynamic(func() s.Attr {…})
			// TODO(mygo 1.0): .Padding(token.PadPopover.Px()) became an attribute of a style made once, as the view runs once: if it changes, give the attribute a signal or a function reading signals, s.Padding(func() … {…}), or the style s.Dynamic(func() s.Attr {…})
			// TODO(mygo 1.0): .Gap(token.GapStack.Px()) became an attribute of a style made once, as the view runs once: if it changes, give the attribute a signal or a function reading signals, s.Gap(func() … {…}), or the style s.Dynamic(func() s.Attr {…})
			// TODO(mygo 1.0): .Background(p.Layer.Widget) became an attribute of a style made once, as the view runs once: if it changes, give the attribute a signal or a function reading signals, s.Background(func() … {…}), or the style s.Dynamic(func() s.Attr {…})
			// TODO(mygo 1.0): .Radius(token.RadiusPopover.Px()) became an attribute of a style made once, as the view runs once: if it changes, give the attribute a signal or a function reading signals, s.Radius(func() … {…}), or the style s.Dynamic(func() s.Attr {…})
			// TODO(mygo 1.0): .Border(token.BorderWidth.Px()) became an attribute of a style made once, as the view runs once: if it changes, give the attribute a signal or a function reading signals, s.BorderWidth(func() … {…}), s.BorderColor(func() … {…}), or the style s.Dynamic(func() s.Attr {…})
			// TODO(mygo 1.0): .ZIndex(token.LayerPopover.Z()) became an attribute of a style made once, as the view runs once: if it changes, give the attribute a signal or a function reading signals, s.ZIndex(func() … {…}), or the style s.Dynamic(func() s.Attr {…})
			panel := ui.Column().Style(style.Margin(token.TitleBarHeight.Px()+token.OffsetQuickOpen.Px(), token.Space0.Px(), token.Space0.Px(), token.Space0.Px()), style.Width(token.DialogWidthWide.Px()), style.Padding(token.PadPopover.Px()), style.Gap(token.GapStack.Px()), style.Background(p.Layer.Widget), style.Radius(token.RadiusPopover.Px()), style.BorderWidth(token.BorderWidth.Px()), style.BorderColor(p.Border.Widget), style.ZIndex(token.LayerPopover.Z())).Role(ui.RoleDialog).Label(name)
			token.ElevationPopover.Apply(panel, p)
			panel.Children(func() {
				// TODO(mygo 1.0): .Gap(token.GapTight.Px()) became an attribute of a style made once, as the view runs once: if it changes, give the attribute a signal or a function reading signals, s.Gap(func() … {…}), or the style s.Dynamic(func() s.Attr {…})
				ui.Row().Style(style.Width(style.Fill), style.Gap(token.GapTight.Px()), style.Align(style.Center)).Children(func() {
					token.TextStrong.Apply(ui.Text(name)).TextColor(p.Text.Primary).SingleLine().Shrink(0)
					secondary(changeDetail(s.index, len(hunks))).Style(style.SingleLine(true), style.Shrink(1), style.MinWidth(0))
					design.Spacer()
					h := hunks[s.index]
					if iconButton("Copy Old Text", icons.Copy, h.OldStart == h.OldEnd) {
						c.WriteClipboard(s.diff.Old.Slice(lineOffset(s.diff.Old, h.OldStart), lineOffset(s.diff.Old, h.OldEnd)))
					}
					if iconButton("Show Diff", icons.Preview, false) {
						s.open = false
						if rel, ok := g.paths.rel(s.path); ok {
							g.openDiff(diffWorkTree, rel)
						}
					}
					if iconButton("Revert Change", icons.Undo, g.busy.Get() != "") {
						g.revertChange(s, h)
					}
					if iconButton("Stage Change", icons.Plus, g.busy.Get() != "") {
						g.stageChange(s, h)
					}
					action.CommandIconButton(icons.ChevronDown, showNextChangeCommand)
					action.CommandIconButton(icons.ChevronUp, showPreviousChangeCommand)
					if iconButton("Close", icons.Close, false) {
						s.open = false
					}
				})
				g.h.ConfigureDiff(s.diff, s.path)
				// TODO(mygo 1.0): c.Key is gone: give an element its key with .Key(k), and keyed rows with ui.For
				editor.DiffView(c.Key("change"), s.diff).FillWidth().Height(token.PeekHeight.Px())
			})
			// TODO(mygo 1.0): PressedOutside() is gone: run the code in .OnPressOutside(func() { … })
			if panel.PressedOutside() || back.OverlayShortcut(0, ui.KeyEscape) {
				s.open = false
			}
		})
	})
}
