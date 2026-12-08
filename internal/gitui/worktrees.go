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
	adding    bool
	path      string
	branch    string
	newBranch bool
}

func (g *Git) openWorktrees() {
	if !g.ready() {
		return
	}
	g.worktrees = worktreeState{listState: openList[git.Worktree]()}
	g.loadWorktrees()
}

func (g *Git) openNewWorktree(branch string) {
	if !g.ready() {
		return
	}
	g.worktrees = worktreeState{listState: openList[git.Worktree](), adding: true, branch: branch}
	g.worktrees.path = g.suggestWorktreePath(branch)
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
	s.gen++
	gen, r := s.begin(), g.repo
	applog.Go(func() {
		items, err := r.Worktrees(g.ctx)
		g.post(func() { s.apply(gen, items, err) })
	})
}

func (g *Git) worktreesDialog() {
	c := ui.Current()
	s := &g.worktrees
	if s.open && !g.ready() {
		s.open = false
	}
	modal(&s.open, "Worktrees", token.DialogWidthWide, func() {
		if s.adding {
			g.worktreeForm()
			return
		}
		switch {
		case s.err != nil:
			errorState("Cannot list the worktrees", s.err, g.loadWorktrees)
		case s.loading && s.items == nil:
			boxedSkeleton("Loading worktrees", func(i int) list.Item {
				return worktreeItem(git.Worktree{Path: placeholderPath(i), Branch: placeholderWord(i)}, i == 0)
			})
		default:
			g.worktreeList()
		}
		w, ok := s.selectedWorktree()
		main := ok && s.selected == 0
		dialog.Actions(func() {
			if button("Add Worktree...", false) {
				s.adding, s.path, s.branch, s.newBranch = true, g.suggestWorktreePath(""), "", false
			}
			if button("Copy Path", !ok) {
				c.WriteClipboard(w.Path)
			}
			if button("Remove", !ok || main || g.busy.Get() != "") {
				g.deleteWorktree(w.Path)
			}
			design.Spacer()
			if button("Close", false) {
				s.open = false
			}
		})
	})
}

func (g *Git) worktreeList() {
	s := &g.worktrees
	items := s.items
	if len(items) == 0 {
		feedback.Empty(feedback.EmptyOptions{Title: "No worktrees", Action: "Add Worktree...", OnAction: func() {
			s.adding, s.path, s.branch, s.newBranch = true, g.suggestWorktreePath(""), "", false
		}})
		return
	}
	s.list.Key = func(i int) any { return items[i].Path }
	s.list.Selected = &s.selected
	boxedList(list.ViewOptions{Label: "Worktrees", RowLabel: func(i int) string { return items[i].Path }}, &s.list, len(items), func(i int) list.Item { return worktreeItem(items[i], i == 0) })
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

func (s *worktreeState) selectedWorktree() (git.Worktree, bool) {
	if s.selected < 0 || s.selected >= len(s.items) {
		return git.Worktree{}, false
	}
	return s.items[s.selected], true
}

func (g *Git) worktreeForm() {
	s := &g.worktrees
	path, branch := strings.TrimSpace(s.path), strings.TrimSpace(s.branch)
	problem := ""
	if path != "" && !filepath.IsAbs(path) {
		problem = "Enter an absolute path."
	}
	field.TextInput("Worktree Location", &s.path, field.InputOptions{Placeholder: "Location", Error: problem, AutoFocus: true, ID: "wt-path"})
	field.TextInput("Worktree Branch", &s.branch, field.InputOptions{Placeholder: "Branch or commit", ID: "wt-branch"})
	action.Checkbox("Create a new branch with this name", &s.newBranch, action.ChoiceOptions{})
	disabled := !filepath.IsAbs(path) || (branch != "" && checkName(branch) != nil) || (s.newBranch && branch == "") || g.busy.Get() != ""
	dialogButtons(func() { s.adding = false }, "Create Worktree", disabled, func() {
		s.adding = false
		commitish, created := branch, ""
		if s.newBranch {
			commitish, created = "", branch
		}
		g.addWorktree(path, commitish, created, g.loadWorktrees)
	})
}
