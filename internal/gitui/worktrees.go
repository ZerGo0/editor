package gitui

import (
	"path/filepath"
	"strings"

	"github.com/ZerGo0/editor/internal/applog"
	"github.com/ZerGo0/editor/internal/design"
	"github.com/ZerGo0/editor/internal/design/action"
	"github.com/ZerGo0/editor/internal/design/badge"
	"github.com/ZerGo0/editor/internal/design/dialog"
	"github.com/ZerGo0/editor/internal/design/feedback"
	"github.com/ZerGo0/editor/internal/design/field"
	"github.com/ZerGo0/editor/internal/design/list"
	"github.com/ZerGo0/editor/internal/design/token"
	"github.com/ZerGo0/editor/internal/git"
	"github.com/ZerGo0/editor/internal/icons"
	"github.com/egoist/mygo/style"
	"github.com/egoist/mygo/ui"
)

const lockedReason = "locked"

type worktreeState struct {
	listState[git.Worktree]
	adding    *ui.Signal[bool]
	path      *ui.Signal[string]
	branch    *ui.Signal[string]
	newBranch *ui.Signal[bool]
}

type worktreeKind int

const (
	worktreeFailed worktreeKind = iota
	worktreeLoading
	worktreeEmpty
	worktreeShown
)

func newWorktreeState() worktreeState {
	return worktreeState{
		listState: newListState[git.Worktree](false),
		adding:    ui.NewSignal(false),
		path:      ui.NewSignal(""),
		branch:    ui.NewSignal(""),
		newBranch: ui.NewSignal(false),
	}
}

func (s *worktreeState) startAdding(path, branch string) {
	s.path.Set(path)
	s.branch.Set(branch)
	s.newBranch.Set(false)
	s.adding.Set(true)
}

func (s *worktreeState) kind() worktreeKind {
	switch {
	case s.err.Get() != nil:
		return worktreeFailed
	case s.loading.Get() && s.items.Get() == nil:
		return worktreeLoading
	case len(s.items.Get()) == 0:
		return worktreeEmpty
	}
	return worktreeShown
}

func (g *Git) openWorktrees() {
	if !g.ready() {
		return
	}
	s := &g.worktrees
	s.reopen()
	s.adding.Set(false)
	s.path.Set("")
	s.branch.Set("")
	s.newBranch.Set(false)
	g.loadWorktrees()
}

func (g *Git) openNewWorktree(branch string) {
	if !g.ready() {
		return
	}
	s := &g.worktrees
	s.reopen()
	s.startAdding(g.suggestWorktreePath(branch), branch)
	g.loadWorktrees()
}

func (g *Git) suggestWorktreePath(branch string) string {
	root := g.repo.WorkDir()
	name := filepath.Base(root)
	if branch != "" {
		_, short, ok := strings.Cut(branch, "/")
		if !ok {
			short = branch
		}
		name += "-" + strings.ReplaceAll(short, "/", "-")
	}
	return filepath.Join(filepath.Dir(root), name)
}

func (g *Git) loadWorktrees() {
	s := &g.worktrees
	gen, r := s.begin(), g.repo
	applog.Go(func() {
		items, err := r.Worktrees(g.ctx)
		g.post(func() { s.apply(gen, items, err) })
	})
}

func (g *Git) worktreesDialog() {
	c := ui.Current()
	s := &g.worktrees
	g.closeWhenUnavailable(s.open)
	modal(s.open, "Worktrees", token.DialogWidthWide, func() {
		ui.DynamicOn(s.adding.Get, func(adding bool) {
			if adding {
				g.worktreeForm()
				return
			}
			g.worktreeManager(c)
		})
	})
}

func (g *Git) worktreeManager(c *ui.Context) {
	s := &g.worktrees
	ui.DynamicOn(s.kind, func(k worktreeKind) {
		switch k {
		case worktreeFailed:
			errorState("Cannot list the worktrees", s.err.Peek(), g.loadWorktrees)
		case worktreeLoading:
			boxedSkeleton("Loading worktrees", func(i int) list.Item {
				return worktreeItem(git.Worktree{Path: placeholderPath(i), Branch: placeholderWord(i)}, i == 0)
			})
		case worktreeEmpty:
			feedback.Empty(feedback.EmptyOptions{Title: "No worktrees", Action: "Add Worktree...", OnAction: g.addWorktreeForm})
		default:
			boxedList(s.rows, listRowKey[git.Worktree],
				list.ViewOptions[listRow[git.Worktree], int]{Label: "Worktrees", Select: s.selected, RowLabel: func(r listRow[git.Worktree]) string { return r.Item.Path }},
				func(r listRow[git.Worktree]) list.Item { return worktreeItem(r.Item, r.Index == 0) })
		}
	})
	unselected := func() bool { return !s.hasSelection() }
	cannotRemove := func() bool { return !s.hasSelection() || s.selected.Get() == 0 || g.isBusy() }
	dialog.Actions(func() {
		button("Add Worktree...", nil, g.addWorktreeForm)
		button("Copy Path", unselected, func() {
			if w, ok := s.current(); ok {
				c.WriteClipboard(w.Path)
			}
		})
		button("Remove", cannotRemove, func() {
			if w, ok := s.current(); ok {
				g.deleteWorktree(w.Path)
			}
		})
		design.Spacer()
		button("Close", nil, func() { s.open.Set(false) })
	})
}

func (g *Git) addWorktreeForm() {
	g.worktrees.startAdding(g.suggestWorktreePath(""), "")
}

func worktreeItem(w git.Worktree, main bool) list.Item {
	label := w.Branch
	if w.Detached {
		label = shortHash(w.HEAD)
	}
	it := list.Item{Label: w.Path, Icon: icons.Folder, Strong: main, Muted: w.Prunable, Tooltip: w.Path}
	it.Trailing = func() {
		secondary(label).Style(style.SingleLine(true))
		if w.Locked {
			badge.Tag(lockedReason, badge.TagOptions{Tone: token.ToneWarning, Icon: icons.Lock})
		}
	}
	return it
}

func (g *Git) worktreeForm() {
	s := &g.worktrees
	path := func() string { return strings.TrimSpace(s.path.Get()) }
	branch := func() string { return strings.TrimSpace(s.branch.Get()) }
	problem := func() string {
		if p := path(); p != "" && !filepath.IsAbs(p) {
			return "Enter an absolute path."
		}
		return ""
	}
	field.TextInput("Worktree Location", s.path, field.InputOptions{Placeholder: "Location", Error: problem, AutoFocus: true, ID: "wt-path"})
	field.TextInput("Worktree Branch", s.branch, field.InputOptions{Placeholder: "Branch or commit", ID: "wt-branch"})
	action.Checkbox("Create a new branch with this name", s.newBranch, action.ChoiceOptions{})
	disabled := func() bool {
		b := branch()
		return !filepath.IsAbs(path()) || (b != "" && checkName(b) != nil) || (s.newBranch.Get() && b == "") || g.isBusy()
	}
	dialogButtons(func() { s.adding.Set(false) }, "Create Worktree", disabled, func() {
		path, branch := path(), branch()
		s.adding.Set(false)
		commitish, created := branch, ""
		if s.newBranch.Peek() {
			commitish, created = "", branch
		}
		g.addWorktree(path, commitish, created, g.loadWorktrees)
	})
}
