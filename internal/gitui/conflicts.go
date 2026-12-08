package gitui

import (
	"context"
	"fmt"
	"io/fs"
	"os"
	"path/filepath"

	"github.com/ZerGo0/editor/internal/applog"
	"github.com/ZerGo0/editor/internal/design"
	"github.com/ZerGo0/editor/internal/design/feedback"
	"github.com/ZerGo0/editor/internal/design/list"
	"github.com/ZerGo0/editor/internal/design/token"
	"github.com/ZerGo0/editor/internal/git"
	"github.com/egoist/mygo/style"
	"github.com/egoist/mygo/ui"
)

type conflictsState struct {
	listState[git.ConflictFile]
	focusList bool
}

func (g *Git) openConflicts() {
	if !g.ready() {
		return
	}
	g.conflicts = conflictsState{listState: openList[git.ConflictFile](), focusList: true}
	g.loadConflicts()
}

func (g *Git) loadConflicts() {
	s := &g.conflicts
	s.gen++
	gen, r := s.begin(), g.repo
	applog.Go(func() {
		items, err := r.Conflicts(g.ctx)
		g.post(func() {
			if !s.apply(gen, items, err) {
				return
			}
			s.clampSelection()
		})
	})
}

func sideState(present bool) string {
	if present {
		return "Modified"
	}
	return "Deleted"
}

func (g *Git) rebasing() bool {
	return g.opState().Kind == git.StateRebasing || g.opState().Kind == git.StateRebaseInteractive
}

func (g *Git) conflictsDialog() {
	s := &g.conflicts
	if s.open && !g.ready() {
		s.open = false
	}
	modal(&s.open, "Conflicts", token.DialogWidthWide, func() {
		if g.rebasing() {
			feedback.Notice(feedback.NoticeOptions{Tone: token.ToneInfo, Text: "During a rebase, Yours is the branch you rebase onto and Theirs is your commit."})
		}
		switch {
		case s.err != nil:
			errorState("Cannot load the conflicts", s.err, g.loadConflicts)
		case s.loading && s.items == nil:
			conflictHeader()
			boxedSkeleton("Loading conflicts", func(i int) list.Item {
				return conflictItem(git.ConflictFile{Path: placeholderPath(i), Ours: true, Theirs: true}, nil)
			})
		case len(s.items) == 0:
			emptyState("No conflicts", "All conflicts are resolved.")
		default:
			g.conflictList()
		}
		f, ok := s.selectedFile()
		busy := g.busy.Get() != ""
		// TODO(mygo 1.0): .Gap(token.GapControl.Px()) became an attribute of a style made once, as the view runs once: if it changes, give the attribute a signal or a function reading signals, s.Gap(func() … {…}), or the style s.Dynamic(func() s.Attr {…})
		ui.Row().Style(style.Width(style.Fill), style.Gap(token.GapControl.Px()), style.Wrap(true)).Children(func() {
			if button("Accept Yours", !ok || busy) {
				g.acceptSide(f.Path, true, true)
			}
			if button("Accept Theirs", !ok || busy) {
				g.acceptSide(f.Path, false, true)
			}
			if button("Resolve Simple Conflicts", len(s.items) == 0 || busy) {
				g.resolveSimple(s.items)
			}
			design.Spacer()
			if button("Close", false) {
				s.open = false
			}
			if primaryButton("Merge...", !ok || !f.Ours || !f.Theirs) {
				s.open = false
				g.openMergeTool(f.Path)
			}
		})
	})
}

func (g *Git) conflictList() {
	s := &g.conflicts
	items := s.items
	s.list.Key = func(i int) any { return items[i].Path }
	s.list.Selected = &s.selected
	conflictHeader()
	merge := func(f git.ConflictFile) {
		s.open = false
		g.openMergeTool(f.Path)
	}
	l := boxedList(list.ViewOptions{Label: "Conflicted Files", RowLabel: func(i int) string { return items[i].Path }}, &s.list, len(items), func(i int) list.Item {
		f := items[i]
		return conflictItem(f, func() { merge(f) })
	})
	if s.focusList {
		// TODO(mygo 1.0): .Focus() gives the focus once and returns nothing in 1.0 (called every frame, it kept it): in a view, .AutoFocus(); from a handler, el.Focus()
		l.Focus()
		s.focusList = false
	}
	// TODO(mygo 1.0): Submitted() is gone: run the code in .OnSubmit(func() { … })
	if f, ok := s.selectedFile(); ok && l.Submitted() && f.Ours && f.Theirs {
		merge(f)
	}
}

func conflictHeader() {
	// TODO(mygo 1.0): .Padding(token.Space0.Px()) became an attribute of a style made once, as the view runs once: if it changes, give the attribute a signal or a function reading signals, s.Padding(func() … {…}), or the style s.Dynamic(func() s.Attr {…})
	// TODO(mygo 1.0): .Gap(token.GapControl.Px()) became an attribute of a style made once, as the view runs once: if it changes, give the attribute a signal or a function reading signals, s.Gap(func() … {…}), or the style s.Dynamic(func() s.Attr {…})
	ui.Row().Style(style.Width(style.Fill), style.Padding(token.Space0.Px(), token.PadRow.Px()), style.Gap(token.GapControl.Px())).Children(func() {
		secondary("Name").Style(style.Grow(1))
		// TODO(mygo 1.0): .Width(token.ColumnMedium.Px()) became an attribute of a style made once, as the view runs once: if it changes, give the attribute a signal or a function reading signals, s.Width(func() … {…}), or the style s.Dynamic(func() s.Attr {…})
		secondary("Yours").Style(style.Width(token.ColumnMedium.Px()))
		// TODO(mygo 1.0): .Width(token.ColumnMedium.Px()) became an attribute of a style made once, as the view runs once: if it changes, give the attribute a signal or a function reading signals, s.Width(func() … {…}), or the style s.Dynamic(func() s.Attr {…})
		secondary("Theirs").Style(style.Width(token.ColumnMedium.Px()))
	})
}

func conflictItem(f git.ConflictFile, merge func()) list.Item {
	it := changedFileItem(f.Path, codeConflict, func(bool, bool) {})
	it.OnClick = nil
	it.OnDoubleClick = func() {
		if f.Ours && f.Theirs {
			merge()
		}
	}
	it.Trailing = func() {
		// TODO(mygo 1.0): .Width(token.ColumnMedium.Px()) became an attribute of a style made once, as the view runs once: if it changes, give the attribute a signal or a function reading signals, s.Width(func() … {…}), or the style s.Dynamic(func() s.Attr {…})
		secondary(sideState(f.Ours)).Style(style.Width(token.ColumnMedium.Px()), style.NoShrink(true))
		// TODO(mygo 1.0): .Width(token.ColumnMedium.Px()) became an attribute of a style made once, as the view runs once: if it changes, give the attribute a signal or a function reading signals, s.Width(func() … {…}), or the style s.Dynamic(func() s.Attr {…})
		secondary(sideState(f.Theirs)).Style(style.Width(token.ColumnMedium.Px()), style.NoShrink(true))
	}
	return it
}

func (s *conflictsState) selectedFile() (git.ConflictFile, bool) {
	if s.selected < 0 || s.selected >= len(s.items) {
		return git.ConflictFile{}, false
	}
	return s.items[s.selected], true
}

func (g *Git) resolveSimple(files []git.ConflictFile) {
	resolved := 0
	g.doSimple("Resolve Simple Conflicts", func(ctx context.Context, r repo) error {
		for _, f := range files {
			if !f.Base || !f.Ours || !f.Theirs {
				continue
			}
			ok, err := resolveClean(ctx, r, f.Path)
			if err != nil {
				return err
			}
			if ok {
				resolved++
			}
		}
		return nil
	}, func() {
		g.h.Notify(fmt.Sprintf("Resolved %d of %d files", resolved, len(files)))
		g.loadConflicts()
		g.reloadAllBuffers()
	})
}

func resolveClean(ctx context.Context, r repo, rel string) (bool, error) {
	base, ours, theirs, err := r.MergeVersions(ctx, rel)
	if err != nil {
		return false, err
	}
	for _, data := range [][]byte{base, ours, theirs} {
		if checkText(data) != nil {
			return false, nil
		}
	}
	m := newMergeModel(string(base), string(ours), string(theirs))
	if !m.clean() {
		return false, nil
	}
	abs := filepath.Join(r.WorkDir(), filepath.FromSlash(rel))
	mode := fs.FileMode(mergeFileMode)
	if info, err := os.Stat(abs); err == nil {
		mode = info.Mode().Perm()
	}
	if err := os.WriteFile(abs, []byte(m.result()), mode); err != nil {
		return false, fmt.Errorf("write %s: %w", rel, err)
	}
	return true, r.MarkResolved(ctx, rel)
}
