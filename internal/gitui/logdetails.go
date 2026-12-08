package gitui

import (
	"context"
	"fmt"
	"slices"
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

type detailData struct {
	files    []git.ChangedFile
	contains []string
	loading  bool
	err      error
}

type detailKind int

const (
	detailFailed detailKind = iota
	detailLoading
	detailEmpty
	detailShown
)

type commitDetails struct {
	oid      string
	data     *ui.Signal[detailData]
	selected *ui.Signal[string]
	split    *ui.Signal[float32]
	gen      int
}

func newCommitDetails() commitDetails {
	return commitDetails{
		data:     ui.NewSignalFunc(detailData{}, nil),
		selected: ui.NewSignal(""),
		split:    ui.NewSignal[float32](filesSplit),
	}
}

func (d *commitDetails) reset() {
	d.gen++
	d.oid = ""
	d.data.Set(detailData{})
	d.selected.Set("")
}

func (d *commitDetails) kind() detailKind {
	data := d.data.Get()
	switch {
	case data.err != nil:
		return detailFailed
	case data.loading:
		return detailLoading
	case len(data.files) == 0:
		return detailEmpty
	}
	return detailShown
}

func (s *logState) loadDetails(cm git.Commit) {
	g := s.g
	d := &s.details
	d.gen++
	gen := d.gen
	d.oid = cm.OID
	d.data.Set(detailData{loading: true})
	d.selected.Set("")
	r := g.repo
	applog.Go(func() {
		files, err := r.CommitFiles(g.ctx, cm.OID)
		contains, _ := r.BranchesContaining(g.ctx, cm.OID)
		g.post(func() {
			if gen != d.gen {
				return
			}
			d.data.Set(detailData{files: files, contains: contains, err: err})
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
	ui.DynamicOn(s.selected.Get, func(oid string) {
		cm, ok := s.commitByOID(oid)
		if !ok {
			ui.Column().Style(style.Width(style.Fill), style.Height(style.Fill), style.Padding(token.PadPanel.Px()), style.Align(style.Center), style.Justify(style.Center)).Children(func() {
				secondary(selectCommitHint).Style(style.SingleLine(true), style.MinWidth(0)).Tooltip(selectCommitHint)
			})
			return
		}
		s.detailsPane(cm)
	})
}

func (s *logState) detailsPane(cm git.Commit) {
	d := &s.details
	ui.SplitVerticalPercent(d.split, func() {
		ui.Column().Style(style.Width(style.Fill), style.Height(style.Fill)).Children(func() {
			headerRow(changedFilesTitle).Style(style.Padding(0, token.PadRow.Px())).Children(func() {
				columnTitle(changedFilesTitle).Style(style.Grow(1), style.Shrink(1), style.MinWidth(0))
				ui.DynamicOn(func() int { return len(d.data.Get().files) }, func(n int) {
					if n > 0 {
						badge.Count(n, badge.CountOptions{})
					}
				})
			})
			s.filesView(cm)
		})
	}, func() {
		ui.ScrollView().Style(style.Width(style.Fill), style.Height(style.Fill)).Children(func() {
			s.g.commitInfo(cm, func() []string { return d.data.Get().contains }, s.focusCommit)
		})
	}).Reset(filesSplit).Style(style.Width(style.Fill), style.Height(style.Fill))
}

func (s *logState) filesView(cm git.Commit) {
	d := &s.details
	ui.DynamicOn(d.kind, func(k detailKind) {
		switch k {
		case detailFailed:
			errorState("Cannot load the changed files", d.data.Peek().err, func() { s.loadDetails(cm) })
		case detailLoading:
			filesSkeleton("Loading files")
		case detailEmpty:
			emptyState("No changes", "")
		default:
			s.fileList(cm)
		}
	})
}

func (s *logState) fileList(cm git.Commit) {
	d := &s.details
	list.View(func() []git.ChangedFile { return d.data.Get().files }, func(f git.ChangedFile) string { return f.Path },
		list.ViewOptions[git.ChangedFile, string]{Label: changedFilesTitle, Select: d.selected, RowLabel: func(f git.ChangedFile) string { return f.Path }},
		func(f git.ChangedFile) list.Item {
			it := changedFileItem(f.Path, f.Status, func(preview, focus bool) { s.g.openDiffWith(commitSource(cm, f), preview, focus) })
			it.Menu = func(m *ui.Menu) { s.g.commitFileMenu(m, cm, f) }
			return it
		}).OnKey(func(k ui.KeyEvent) bool {
		i := slices.IndexFunc(d.data.Peek().files, func(f git.ChangedFile) bool { return f.Path == d.selected.Peek() })
		if i < 0 {
			return false
		}
		f := d.data.Peek().files[i]
		if keyIs(k, 0, ui.KeyEnter) {
			s.g.openDiffWith(commitSource(cm, f), false, true)
			return true
		}
		return s.g.commitFileKeys(k, cm, f)
	})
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

func (g *Git) commitInfo(cm git.Commit, contains func() []string, focus func(string)) {
	c := ui.Current()
	p := token.Of()
	now := c.Now()
	ui.Column().Style(style.Width(style.Fill), style.Padding(token.PadView.Px()), style.Gap(token.GapStack.Px())).Children(func() {
		token.TextStrong.Apply(ui.Text(cm.Subject)).Style(style.TextColor(p.Text.Primary), style.Wrap(true)).Selectable()
		if body := strings.TrimSpace(cm.Body); body != "" {
			paragraph(body).Selectable()
		}
		ui.Row().Style(style.Gap(token.GapInline.Px()), style.Align(style.Center), style.Wrap(true)).Children(func() {
			token.TextMono.Apply(ui.Text(cm.OID)).Style(style.TextColor(p.Text.Secondary)).Selectable()
			iconButton("Copy Hash", icons.Copy, nil, func() { c.WriteClipboard(cm.OID) })
		})
		secondary(fmt.Sprintf("%s <%s>, %s", cm.Author, cm.AuthorEmail, formatTime(cm.AuthorTime, now))).Style(style.Wrap(true)).Selectable()
		if cm.Committer != "" && cm.Committer != cm.Author {
			secondary(fmt.Sprintf("Committed by %s, %s", cm.Committer, formatTime(cm.CommitTime, now))).Style(style.Wrap(true))
		}
		if len(cm.Parents) > 0 {
			ui.Row().Style(style.Gap(token.GapInline.Px()), style.Align(style.Center), style.Wrap(true)).Children(func() {
				secondary("Parents:")
				for _, parent := range cm.Parents {
					smallButton(shortHash(parent), func() bool { return focus == nil }, func() {
						if focus != nil {
							focus(parent)
						}
					})
				}
			})
		}
		if contains != nil {
			secondary(func() string { return containedIn(contains()) }).Style(style.Wrap(true)).Hidden(func() bool { return len(contains()) == 0 })
		}
	})
}

func containedIn(contains []string) string {
	shown := contains[:min(len(contains), containsShown)]
	label := "In " + strings.Join(shown, ", ")
	if more := len(contains) - len(shown); more > 0 {
		label += fmt.Sprintf(" and %d more", more)
	}
	return label
}
