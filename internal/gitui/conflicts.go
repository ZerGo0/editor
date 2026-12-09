package gitui

import (
	"context"
	"fmt"
	"io/fs"
	"os"
	"path/filepath"

	"github.com/ZerGo0/editor/internal/applog"
	"github.com/ZerGo0/editor/internal/design"
	"github.com/ZerGo0/editor/internal/design/action"
	"github.com/ZerGo0/editor/internal/design/feedback"
	"github.com/ZerGo0/editor/internal/design/list"
	"github.com/ZerGo0/editor/internal/design/token"
	"github.com/ZerGo0/editor/internal/git"
	"github.com/egoist/mygo/style"
	"github.com/egoist/mygo/ui"
)

type conflictsState struct {
	listState[git.ConflictFile]
}

type conflictsKind int

const (
	conflictsFailed conflictsKind = iota
	conflictsLoading
	conflictsEmpty
	conflictsShown
)

func newConflictsState() conflictsState {
	return conflictsState{listState: newListState[git.ConflictFile](false)}
}

func (s *conflictsState) kind() conflictsKind {
	switch {
	case s.err.Get() != nil:
		return conflictsFailed
	case s.loading.Get() && s.items.Get() == nil:
		return conflictsLoading
	case len(s.items.Get()) == 0:
		return conflictsEmpty
	}
	return conflictsShown
}

func (g *Git) openConflicts() {
	if !g.ready() {
		return
	}
	g.conflicts.reopen()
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
	g.closeWhenUnavailable(s.open)
	modal(s.open, "Conflicts", token.DialogWidthWide, func() {
		ui.Show(g.rebasing, func() {
			feedback.Notice(feedback.NoticeOptions{Tone: token.ToneInfo, Text: "During a rebase, Yours is the branch you rebase onto and Theirs is your commit."})
		})
		ui.DynamicOn(s.kind, func(k conflictsKind) {
			switch k {
			case conflictsFailed:
				errorState("Cannot load the conflicts", s.err.Peek(), g.loadConflicts)
			case conflictsLoading:
				conflictHeader()
				boxedSkeleton("Loading conflicts", func(i int) list.Item {
					return conflictItem(git.ConflictFile{Path: placeholderPath(i), Ours: true, Theirs: true})
				})
			case conflictsEmpty:
				emptyState("No conflicts", "All conflicts are resolved.")
			default:
				g.conflictList()
			}
		})
		noFile := func() bool { _, ok := s.selectedFile(); return !ok || g.isBusy() }
		cannotMerge := func() bool { f, ok := s.selectedFile(); return !ok || !f.Ours || !f.Theirs }
		ui.Row().Style(style.Width(style.Fill), style.Gap(token.GapControl.Px()), style.Wrap(true)).Children(func() {
			button("Accept Yours", noFile, func() { g.acceptSelected(true) })
			button("Accept Theirs", noFile, func() { g.acceptSelected(false) })
			button("Resolve Simple Conflicts", s.emptyOr(g.isBusy), func() { g.resolveSimple(s.items.Peek()) })
			design.Spacer()
			button("Close", nil, func() { s.open.Set(false) })
			action.Button("Merge...", action.ButtonOptions{Variant: action.Primary, Disabled: cannotMerge}).OnClick(func() {
				if f, ok := s.selectedFile(); ok {
					g.mergeConflict(f)
				}
			})
		})
	})
}

func (g *Git) acceptSelected(ours bool) {
	if f, ok := g.conflicts.selectedFile(); ok {
		g.acceptSide(f.Path, ours, true)
	}
}

func (g *Git) mergeConflict(f git.ConflictFile) {
	g.conflicts.open.Set(false)
	g.openMergeTool(f.Path)
}

func (g *Git) conflictList() {
	s := &g.conflicts
	conflictHeader()
	l := boxedList(s.rows, listRowKey[git.ConflictFile],
		list.ViewOptions[listRow[git.ConflictFile], int]{Label: "Conflicted Files", Select: s.selected, RowLabel: func(r listRow[git.ConflictFile]) string { return r.Item.Path }},
		func(r listRow[git.ConflictFile]) list.Item { return conflictItem(r.Item) })
	l.AutoFocus()
	l.OnActivate(func(r listRow[git.ConflictFile]) {
		if r.Item.Ours && r.Item.Theirs {
			g.mergeConflict(r.Item)
		}
	})
}

func conflictHeader() {
	ui.Row().Style(style.Width(style.Fill), style.Padding(token.Space0.Px(), token.PadRow.Px()), style.Gap(token.GapControl.Px())).Children(func() {
		secondary("Name").Style(style.Grow(1))
		secondary("Yours").Style(style.Width(token.ColumnMedium.Px()))
		secondary("Theirs").Style(style.Width(token.ColumnMedium.Px()))
	})
}

func conflictItem(f git.ConflictFile) list.Item {
	it := changedFileItem(f.Path, codeConflict, func(bool, bool) {})
	it.OnClick, it.OnDoubleClick = nil, nil
	it.Trailing = func() {
		secondary(sideState(f.Ours)).Style(style.Width(token.ColumnMedium.Px()), style.NoShrink(true))
		secondary(sideState(f.Theirs)).Style(style.Width(token.ColumnMedium.Px()), style.NoShrink(true))
	}
	return it
}

func (s *conflictsState) selectedFile() (git.ConflictFile, bool) {
	items, i := s.items.Get(), s.selected.Get()
	if i < 0 || i >= len(items) {
		return git.ConflictFile{}, false
	}
	return items[i], true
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
