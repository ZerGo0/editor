package gitui

import (
	"slices"
	"strings"
	"testing"

	"github.com/ZerGo0/editor/internal/git"
	"github.com/egoist/mygo/ui"
)

const (
	doomedBranch = "doomed-branch"
	headMain     = "HEAD -> main"
	graphTag     = "v9.9.9"
	tagRefPrefix = "tag: "
)

func setTopRefs(r *fakeRepo, refs ...string) {
	r.mu.Lock()
	defer r.mu.Unlock()
	commits := append([]git.Commit(nil), r.commits...)
	commits[0].Refs = refs
	r.commits = commits
}

func requireGraphLabelFollows(t *testing.T, label string, before, after []string, act func(g *Git, h *fakeHost), call string) {
	t.Helper()
	ui.TakeTurn(t)
	g, h, r, tt := openScrolledGraph(t, false)
	setTopRefs(r, before...)
	g.reloadGraph()
	shown := func() bool { tt.Frame(); return tt.HasText(label) }
	was := slices.ContainsFunc(before, func(ref string) bool { return strings.HasSuffix(ref, label) })
	h.drain(t, func() bool { return shown() == was })
	setTopRefs(r, after...)
	act(g, h)
	h.drain(t, func() bool { return r.called(call) })
	h.drain(t, func() bool { return shown() != was })
}

func TestDeleteBranchRefreshesTheGraphLabels(t *testing.T) {
	t.Parallel()
	requireGraphLabelFollows(t, doomedBranch, []string{headMain, doomedBranch}, []string{headMain},
		func(g *Git, _ *fakeHost) { g.deleteBranch(doomedBranch) }, "delete "+doomedBranch+" force false")
}

func TestDeleteTagRefreshesTheGraphLabels(t *testing.T) {
	t.Parallel()
	requireGraphLabelFollows(t, graphTag, []string{headMain, tagRefPrefix + graphTag}, []string{headMain},
		func(g *Git, _ *fakeHost) { g.deleteTag(graphTag) }, "delete tag "+graphTag)
}

func TestCreateTagRefreshesTheGraphLabels(t *testing.T) {
	t.Parallel()
	requireGraphLabelFollows(t, graphTag, []string{headMain}, []string{headMain, tagRefPrefix + graphTag},
		func(g *Git, h *fakeHost) {
			h.answer = "release"
			g.askTagMessage(graphTag, "HEAD")
		}, "create tag "+graphTag)
}
