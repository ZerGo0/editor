package git

import (
	"context"
	"fmt"
	"strings"
)

const defaultCommitish = "HEAD"

type Worktree struct {
	Path     string
	HEAD     string
	Branch   string
	Bare     bool
	Detached bool
	Locked   bool
	Prunable bool
}

func (r *Repo) Worktrees(ctx context.Context) ([]Worktree, error) {
	out, err := r.read(ctx, "worktree", "list", "--porcelain", "-z")
	if err != nil {
		return nil, err
	}
	return parseWorktrees(out)
}

func parseWorktrees(data []byte) ([]Worktree, error) {
	var trees []Worktree
	var cur *Worktree
	finish := func() {
		if cur != nil {
			trees = append(trees, *cur)
			cur = nil
		}
	}
	for _, rec := range strings.Split(string(data), nulSeparator) {
		if rec == "" {
			finish()
			continue
		}
		key, value, _ := strings.Cut(rec, " ")
		if key == "worktree" {
			finish()
			cur = &Worktree{Path: value}
			continue
		}
		if cur == nil {
			return nil, fmt.Errorf("git worktree list: unexpected record %q", rec)
		}
		switch key {
		case "HEAD":
			cur.HEAD = value
		case "branch":
			cur.Branch = strings.TrimPrefix(value, headRefPrefix)
		case "bare":
			cur.Bare = true
		case "detached":
			cur.Detached = true
		case "locked":
			cur.Locked = true
		case "prunable":
			cur.Prunable = true
		}
	}
	finish()
	return trees, nil
}

func (r *Repo) AddWorktree(ctx context.Context, path, commitish, newBranch string) error {
	if err := checkLocation(path); err != nil {
		return err
	}
	if commitish == "" {
		commitish = defaultCommitish
	}
	if err := checkRef(commitish); err != nil {
		return err
	}
	args := []string{"worktree", "add"}
	if newBranch != "" {
		if err := checkRef(newBranch); err != nil {
			return err
		}
		args = append(args, "-b", newBranch)
	}
	_, err := r.write(ctx, append(args, path, commitish)...)
	return err
}

func (r *Repo) RemoveWorktree(ctx context.Context, path string, force bool) error {
	if err := checkLocation(path); err != nil {
		return err
	}
	args := []string{"worktree", "remove"}
	if force {
		args = append(args, "--force")
	}
	_, err := r.write(ctx, append(args, "--", path)...)
	return err
}
