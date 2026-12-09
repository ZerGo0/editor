package gitui

import (
	"cmp"
	"context"
	"fmt"
	"path/filepath"
	"regexp"
	"strings"

	"github.com/ZerGo0/editor/internal/applog"
	"github.com/ZerGo0/editor/internal/git"
	"github.com/ZerGo0/editor/internal/icons"
)

const (
	worktreePathPrompt  = "Please provide a worktree path"
	worktreeDirSuffix   = ".worktrees"
	worktreeDirSep      = "-"
	noWorktreesRow      = "This repository has no worktrees."
	openWorktreeLabel   = "Open Worktree in Current Window"
	openWorktreeNew     = "Open Worktree in New Window"
	createBranchLabel   = "Create New Branch"
	forceDeleteLabel    = "Force Delete"
	worktreeDirtyMarker = "contains modified or untracked files"
	detachedLabel       = "detached"
)

var worktreeExists = regexp.MustCompile("fatal: '([^']+)' already exists")

type folderOpener interface {
	OpenFolder(root string, newWindow bool)
}

func (g *Git) openFolderAt(path string, newWindow bool) {
	opener, ok := g.h.(folderOpener)
	if !ok {
		g.h.Notify("Opening folders is not available in this window.")
		return
	}
	opener.OpenFolder(path, newWindow)
}

func (g *Git) withWorktrees(then func([]git.Worktree)) {
	r := g.repo
	applog.Go(func() {
		trees, err := r.Worktrees(g.ctx)
		g.post(func() {
			if err != nil {
				g.showError("Cannot list the worktrees", err)
				return
			}
			then(trees)
		})
	})
}

func (g *Git) startCreateWorktree() {
	g.openRefs(refSpec{
		title:       createWorktreeTitle,
		placeholder: "Select a branch or tag to create the new worktree from",
		query:       refQuery{kinds: allRefKinds},
		pinCommands: true,
		commands: func(string) []popupCommand {
			return []popupCommand{{label: "Create new branch...", icon: icons.Plus, run: g.worktreeFromNewBranch}}
		},
		pick: g.worktreeFromRef,
	})
}

func (g *Git) worktreeFromNewBranch() {
	g.promptBranchName("", func(name string) { g.promptWorktreePath(headRev, name) })
}

func (g *Git) worktreeFromRef(e branchEntry) {
	if e.kind == kindLocal && e.name == g.currentBranch() {
		g.choose(question{
			message: fmt.Sprintf("Branch \"%s\" is already checked out in the current repository.", e.name),
			action:  createBranchLabel,
		}, func(int) { g.worktreeFromNewBranch() })
		return
	}
	g.withWorktrees(func(trees []git.Worktree) {
		if e.kind == kindLocal {
			for _, w := range trees {
				if w.Branch == e.name {
					g.worktreeInUse(fmt.Sprintf("Branch \"%s\" is already checked out in the worktree at \"%s\".", e.name, w.Path), w.Path)
					return
				}
			}
		}
		g.promptWorktreePath(e.name, "")
	})
}

func (g *Git) promptWorktreePath(commitish, branch string) {
	name := strings.ReplaceAll(cmp.Or(branch, commitish), "/", worktreeDirSep)
	g.withWorktrees(func(trees []git.Worktree) {
		root := g.repo.WorkDir()
		def := filepath.Join(filepath.Dir(root), filepath.Base(root)+worktreeDirSuffix, name)
		if len(trees) > 0 && trees[0].Path != root {
			def = filepath.Join(filepath.Dir(root), name)
		}
		g.h.Ask(worktreePathPrompt, promptAction, def, func(path string) error {
			if path == "" {
				return nil
			}
			g.addWorktree(uniqueWorktreePath(path, trees), commitish, branch, nil)
			return nil
		})
	})
}

func uniqueWorktreePath(path string, trees []git.Worktree) string {
	taken := func(p string) bool {
		for _, w := range trees {
			if filepath.Clean(w.Path) == filepath.Clean(p) {
				return true
			}
		}
		return false
	}
	unique := path
	for n := 1; taken(unique); n++ {
		unique = fmt.Sprintf("%s-%d", path, n)
	}
	return unique
}

func (g *Git) addWorktree(path, commitish, branch string, done func()) {
	var conflict, conflictPath string
	g.do(op{
		title:  "Create Worktree",
		banner: true,
		run: func(ctx context.Context, r repo, _ func(string)) (git.OpResult, error) {
			err := r.AddWorktree(ctx, path, commitish, branch)
			if err == nil {
				return git.OpResult{}, nil
			}
			if m := worktreeBranchUsed.FindStringSubmatch(err.Error()); m != nil {
				conflict, conflictPath = fmt.Sprintf("Branch \"%s\" is already checked out in the worktree at \"%s\".", m[1], m[2]), m[2]
				return git.OpResult{}, nil
			}
			if m := worktreeExists.FindStringSubmatch(err.Error()); m != nil {
				conflict, conflictPath = fmt.Sprintf("A worktree already exists at \"%s\".", m[1]), m[1]
				return git.OpResult{}, nil
			}
			return git.OpResult{}, err
		},
		done: func(git.OpResult) {
			if conflict != "" {
				g.worktreeInUse(conflict, conflictPath)
				return
			}
			if done != nil {
				done()
			}
		},
	})
}

func (g *Git) worktreeInUse(message, path string) {
	g.choose(question{message: message, actions: []string{openWorktreeLabel, openWorktreeNew}}, func(i int) {
		g.openFolderAt(path, i == 1)
	})
}

func (g *Git) openDeleteWorktree() {
	g.withWorktrees(func(trees []git.Worktree) {
		if len(trees) > 0 {
			trees = trees[1:]
		}
		r := g.repo
		applog.Go(func() {
			items := make([]pickItem, 0, len(trees))
			for _, w := range trees {
				items = append(items, pickItem{label: filepath.Base(w.Path), description: worktreeDescription(g.ctx, r, w), icon: icons.Folder, run: func() { g.deleteWorktree(w.Path) }})
			}
			if len(items) == 0 {
				items = append(items, pickItem{label: noWorktreesRow, icon: icons.Info})
			}
			g.post(func() { g.openItems(deleteWorktreeTitle, "Select a worktree to delete", items) })
		})
	})
}

func worktreeDescription(ctx context.Context, r repo, w git.Worktree) string {
	branch := w.Branch
	if w.Detached {
		branch = detachedLabel
	}
	parts := []string{branch, refShortHash(w.HEAD)}
	if commits, err := r.Log(ctx, git.LogOptions{Revs: []string{w.HEAD}, Max: 1}); err == nil && len(commits) > 0 {
		parts = append(parts, commits[0].Subject)
	}
	return strings.Join(append(parts, w.Path), detailSeparator)
}

func (g *Git) deleteWorktree(path string) {
	dirty := false
	g.do(op{
		title:  "Delete Worktree",
		banner: true,
		run: func(ctx context.Context, r repo, _ func(string)) (git.OpResult, error) {
			err := r.RemoveWorktree(ctx, path, false)
			if err != nil && strings.Contains(err.Error(), worktreeDirtyMarker) {
				dirty = true
				return git.OpResult{}, nil
			}
			return git.OpResult{}, err
		},
		done: func(git.OpResult) {
			if g.worktrees.open.Peek() {
				g.loadWorktrees()
			}
			if !dirty {
				return
			}
			g.confirm(question{
				message:     "The worktree contains modified or untracked files. Do you want to force delete?",
				detail:      "Worktree: " + path,
				action:      forceDeleteLabel,
				destructive: true,
			}, func() {
				g.doSimple("Delete Worktree", func(ctx context.Context, r repo) error { return r.RemoveWorktree(ctx, path, true) }, nil)
			})
		},
	})
}
