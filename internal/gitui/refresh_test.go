package gitui

import (
	"testing"

	"github.com/ZerGo0/editor/internal/git"
)

func refreshNowFromTimer(g *Git) {
	g.refresh.timer.Stop()
	g.refreshPending()
}

func addBranch(r *fakeRepo, name string, ahead int) {
	r.mu.Lock()
	defer r.mu.Unlock()
	r.branches = append(r.branches, git.Branch{Name: name})
	r.status = &git.Status{Branch: "main", Ahead: ahead}
}

func TestWorkTreeChangesReloadOnlyTheStatusWhileGitIsWatched(t *testing.T) {
	t.Parallel()
	r := &fakeRepo{status: &git.Status{Branch: "main"}, branches: []git.Branch{{Name: "main"}}, watching: true}
	g, h := newFakeGit(t, r)
	addBranch(r, "feature", 1)
	g.DiskChanged()
	refreshNowFromTimer(g)
	h.drain(t, func() bool { return g.status().Ahead == 1 })
	if got := len(g.branchList()); got != 1 {
		t.Fatalf("a work tree change reloaded the branches: %d", got)
	}
	g.scheduleRefresh()
	refreshNowFromTimer(g)
	h.drain(t, func() bool { return len(g.branchList()) == 2 })
}

func TestWorkTreeChangesReloadEverythingWhenGitIsNotWatched(t *testing.T) {
	t.Parallel()
	r := &fakeRepo{status: &git.Status{Branch: "main"}, branches: []git.Branch{{Name: "main"}}}
	g, h := newFakeGit(t, r)
	h.drain(t, func() bool { return g.refresh.unwatched })
	addBranch(r, "feature", 1)
	g.DiskChanged()
	refreshNowFromTimer(g)
	h.drain(t, func() bool { return len(g.branchList()) == 2 })
}
