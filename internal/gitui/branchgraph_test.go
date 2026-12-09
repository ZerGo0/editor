package gitui

import (
	"testing"

	"github.com/ZerGo0/editor/internal/git"
	"github.com/egoist/mygo/ui"
)

const doomedBranch = "doomed-branch"

func setTopRefs(r *fakeRepo, refs ...string) {
	r.mu.Lock()
	defer r.mu.Unlock()
	commits := append([]git.Commit(nil), r.commits...)
	commits[0].Refs = refs
	r.commits = commits
}

func TestDeleteBranchRefreshesTheGraphLabels(t *testing.T) {
	t.Parallel()
	ui.TakeTurn(t)
	g, h, r, tt := openScrolledGraph(t, false)
	setTopRefs(r, "HEAD -> main", doomedBranch)
	g.reloadGraph()
	h.drain(t, func() bool { tt.Frame(); return tt.HasText(doomedBranch) })
	setTopRefs(r, "HEAD -> main")
	g.deleteBranch(doomedBranch)
	h.drain(t, func() bool { return r.called("delete " + doomedBranch + " force false") })
	h.drain(t, func() bool { tt.Frame(); return !tt.HasText(doomedBranch) })
}
