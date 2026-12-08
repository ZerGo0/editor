package gitui

import (
	"context"
	"fmt"
	"strings"

	"github.com/ZerGo0/editor/internal/applog"
	"github.com/ZerGo0/editor/internal/design/badge"
	"github.com/ZerGo0/editor/internal/design/list"
	"github.com/ZerGo0/editor/internal/design/token"
	"github.com/ZerGo0/editor/internal/git"
	"github.com/ZerGo0/editor/internal/icons"
	"github.com/egoist/mygo/style"
	"github.com/egoist/mygo/ui"
)

const (
	containsShown = 6
	filesSplit    = 55

	selectCommitHint  = "Select a commit to see its files and details"
	changedFilesTitle = "Changed Files"
)

// TODO(mygo 1.0): ui.ListState is gone: List takes items, a key and a row function; selection is a *ui.Signal[K] or a *ui.Set[K]
type commitDetails struct {
	oid      string
	files    []git.ChangedFile
	contains []string
	loading  bool
	err      error
	list     ui.ListState
	selected int
	gen      int
	split    float32
}

func (s *logState) loadDetails(cm git.Commit) {
	g := s.g
	d := &s.details
	d.gen++
	gen := d.gen
	split := d.split
	if split == 0 {
		split = filesSplit
	}
	*d = commitDetails{oid: cm.OID, loading: true, selected: -1, gen: gen, split: split}
	r := g.repo
	applog.Go(func() {
		files, err := r.CommitFiles(g.ctx, cm.OID)
		contains, _ := r.BranchesContaining(g.ctx, cm.OID)
		g.post(func() {
			if gen != d.gen {
				return
			}
			d.loading, d.err, d.files, d.contains = false, err, files, contains
		})
	})
}

func commitSource(cm git.Commit, f git.ChangedFile) diffSource {
	src := diffSource{kind: diffCommit, path: f.Path, oldPath: f.OrigPath, rev: cm.OID}
	if len(cm.Parents) > 0 {
		src.parent = cm.Parents[0]
	}
	return src
}

func (s *logState) detailsView() {
	cm, ok := s.selectedCommit()
	// TODO(mygo 1.0): this if runs once, as the view is made: if it depends on state, use ui.Show, ui.For or ui.Dynamic
	if !ok {
		// TODO(mygo 1.0): .Padding(token.PadPanel.Px()) became an attribute of a style made once, as the view runs once: if it changes, give the attribute a signal or a function reading signals, s.Padding(func() … {…}), or the style s.Dynamic(func() s.Attr {…})
		ui.Column().Style(style.Width(style.Fill), style.Height(style.Fill), style.Padding(token.PadPanel.Px()), style.Align(style.Center), style.Justify(style.Center)).Children(func() {
			secondary(selectCommitHint).Style(style.SingleLine(true), style.MinWidth(0)).Tooltip(selectCommitHint)
		})
		return
	}
	d := &s.details
	// TODO(mygo 1.0): ui.SplitVerticalPercent takes a signal in 1.0, not a pointer: keep d.split in a *ui.Signal and pass it
	// TODO(mygo 1.0): SplitReset is a split's .Reset in 1.0, called before Style
	ui.SplitVerticalPercent(&d.split, func() {
		ui.Column().Style(style.Width(style.Fill), style.Height(style.Fill)).Children(func() {
			// TODO(mygo 1.0): .Padding(token.PadRow.Px()) became an attribute of a style made once, as the view runs once: if it changes, give the attribute a signal or a function reading signals, s.Padding(func() … {…}), or the style s.Dynamic(func() s.Attr {…})
			headerRow(changedFilesTitle).Style(style.Padding(0, token.PadRow.Px())).Children(func() {
				columnTitle(changedFilesTitle).Style(style.Grow(1), style.Shrink(1), style.MinWidth(0))
				if len(d.files) > 0 {
					badge.Count(len(d.files), badge.CountOptions{})
				}
			})
			s.filesView(cm)
		})
	}, func() {
		ui.ScrollView().Style(style.Width(style.Fill), style.Height(style.Fill)).Children(func() { s.g.commitInfo(cm, d.contains, s.focusCommit) })
	}).SplitReset(filesSplit).Style(style.Width(style.Fill), style.Height(style.Fill))
}

func (s *logState) filesView(cm git.Commit) {
	c := ui.Current()
	d := &s.details
	switch {
	case d.err != nil:
		errorState("Cannot load the changed files", d.err, func() { s.loadDetails(cm) })
		return
	case d.loading:
		filesSkeleton("Loading files")
		return
	case len(d.files) == 0:
		emptyState("No changes", "")
		return
	}
	files := d.files
	d.list.Key = func(i int) any { return files[i].Path }
	d.list.Selected = &d.selected
	// TODO(mygo 1.0): c.Key is gone: give an element its key with .Key(k), and keyed rows with ui.For
	l := list.View(c.Key("files"), &d.list, len(files), list.ViewOptions{Label: changedFilesTitle, RowLabel: func(i int) string { return files[i].Path }}, func(i int) list.Item {
		f := files[i]
		it := changedFileItem(f.Path, f.Status, func(preview, focus bool) { s.g.openDiffWith(commitSource(cm, f), preview, focus) })
		it.Menu = func(m *ui.Menu) { s.g.commitFileMenu(m, cm, f) }
		return it
	})
	if d.selected < 0 || d.selected >= len(files) {
		return
	}
	if l.Submitted() {
		s.g.openDiffWith(commitSource(cm, files[d.selected]), false, true)
	}
	s.g.commitFileKeys(l, cm, files[d.selected])
}

func (g *Git) commitFileMenu(m *ui.Menu, cm git.Commit, f git.ChangedFile) {
	c := ui.Current()
	src := commitSource(cm, f)
	m.Item("Show Diff").Shortcut(showDiffMods, showDiffKey).OnClick(func() {
		g.openDiffSource(src)
	})
	m.Item("Compare with Local").OnClick(func() {
		g.openDiffSource(diffSource{kind: diffCompare, path: f.Path, rev: cm.OID})
	})
	m.Item("Compare Before with Local").Disabled(src.parent == "").OnClick(func() {
		g.openDiffSource(diffSource{kind: diffCompare, path: beforePath(f), rev: src.parent})
	})
	m.Item("Open File").Shortcut(0, jumpToSourceKey).OnClick(func() {
		g.jumpToSource(f.Path)
	})
	m.Item("Revert Selected Changes").Disabled(src.parent == "").OnClick(func() {
		g.revertCommitFile(cm, f)
	})
	m.Separator()
	m.Item("Show History").OnClick(func() {
		g.fileHistory(f.Path)
	})
	m.Item("Copy Path").OnClick(func() {
		c.WriteClipboard(f.Path)
	})
}

func beforePath(f git.ChangedFile) string {
	if f.OrigPath != "" {
		return f.OrigPath
	}
	return f.Path
}

func (g *Git) revertCommitFile(cm git.Commit, f git.ChangedFile) {
	if len(cm.Parents) == 0 {
		g.h.Notify("The first commit has no parent to revert to.")
		return
	}
	parent, paths := cm.Parents[0], []string{f.Path}
	if f.OrigPath != "" {
		paths = append(paths, f.OrigPath)
	}
	g.doSimple("Revert Changes", func(ctx context.Context, r repo) error {
		fds, err := r.DiffCommits(ctx, parent, cm.OID, paths...)
		if err != nil {
			return err
		}
		for _, fd := range fds {
			patch := git.BuildPatch(fd, func(int, int) bool { return true }, false)
			if err := r.Apply(ctx, patch, false, true); err != nil {
				return fmt.Errorf("revert %s: %w", fd.Path(), err)
			}
		}
		return nil
	}, func() { g.reloadBuffers(paths) })
}

func (g *Git) commitInfo(cm git.Commit, contains []string, focus func(string)) {
	c := ui.Current()
	p := token.Of()
	now := c.Now()
	// TODO(mygo 1.0): .Padding(token.PadView.Px()) became an attribute of a style made once, as the view runs once: if it changes, give the attribute a signal or a function reading signals, s.Padding(func() … {…}), or the style s.Dynamic(func() s.Attr {…})
	// TODO(mygo 1.0): .Gap(token.GapStack.Px()) became an attribute of a style made once, as the view runs once: if it changes, give the attribute a signal or a function reading signals, s.Gap(func() … {…}), or the style s.Dynamic(func() s.Attr {…})
	ui.Column().Style(style.Width(style.Fill), style.Padding(token.PadView.Px()), style.Gap(token.GapStack.Px())).Children(func() {
		token.TextStrong.Apply(ui.Text(cm.Subject)).TextColor(p.Text.Primary).Wrap().Selectable()
		if body := strings.TrimSpace(cm.Body); body != "" {
			paragraph(body).Selectable()
		}
		// TODO(mygo 1.0): .Gap(token.GapInline.Px()) became an attribute of a style made once, as the view runs once: if it changes, give the attribute a signal or a function reading signals, s.Gap(func() … {…}), or the style s.Dynamic(func() s.Attr {…})
		ui.Row().Style(style.Gap(token.GapInline.Px()), style.Align(style.Center), style.Wrap(true)).Children(func() {
			token.TextMono.Apply(ui.Text(cm.OID)).TextColor(p.Text.Secondary).Selectable()
			if iconButton("Copy Hash", icons.Copy, false) {
				c.WriteClipboard(cm.OID)
			}
		})
		secondary(fmt.Sprintf("%s <%s>, %s", cm.Author, cm.AuthorEmail, formatTime(cm.AuthorTime, now))).Style(style.Wrap(true)).Selectable()
		if cm.Committer != "" && cm.Committer != cm.Author {
			secondary(fmt.Sprintf("Committed by %s, %s", cm.Committer, formatTime(cm.CommitTime, now))).Style(style.Wrap(true))
		}
		if len(cm.Parents) > 0 {
			// TODO(mygo 1.0): .Gap(token.GapInline.Px()) became an attribute of a style made once, as the view runs once: if it changes, give the attribute a signal or a function reading signals, s.Gap(func() … {…}), or the style s.Dynamic(func() s.Attr {…})
			ui.Row().Style(style.Gap(token.GapInline.Px()), style.Align(style.Center), style.Wrap(true)).Children(func() {
				secondary("Parents:")
				for _, parent := range cm.Parents {
					if smallButton(shortHash(parent), focus == nil) && focus != nil {
						focus(parent)
					}
				}
			})
		}
		if len(contains) > 0 {
			shown := contains[:min(len(contains), containsShown)]
			label := "In " + strings.Join(shown, ", ")
			if more := len(contains) - len(shown); more > 0 {
				label += fmt.Sprintf(" and %d more", more)
			}
			secondary(label).Style(style.Wrap(true))
		}
	})
}
