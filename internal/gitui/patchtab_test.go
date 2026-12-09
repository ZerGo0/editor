package gitui

import (
	"context"
	"testing"

	"github.com/ZerGo0/editor/internal/git"
	"github.com/ZerGo0/editor/internal/testutil"
	"github.com/egoist/mygo/ui"
)

const (
	stashDiffViewID  = "git-stash:abc"
	stashRowLabel    = "#0: WIP on main"
	stashViewCommand = "git.stashView"
	diffOfTaskfile   = "Diff of Taskfile.yml"
)

func (r *fakeRepo) StashShow(context.Context, int) ([]git.FileDiff, error) {
	return []git.FileDiff{oneLineDiff("a.txt", "old", "new")}, nil
}

func requireNoSignalWrites(t *testing.T, tt *ui.Tester) {
	t.Helper()
	testutil.MustBeQuiet(t, tt)
	if s := tt.StaticEffects(); len(s) > 0 {
		t.Errorf("watches that read no signal: %v", s)
	}
}

func TestOpeningAStashDiffWritesNoSignalInABody(t *testing.T) {
	t.Parallel()
	ui.TakeTurn(t)
	r := &fakeRepo{status: &git.Status{Branch: "main", OID: "a"}, stashes: []git.Stash{{Index: 0, OID: "abc", Message: "WIP on main"}}}
	g, h := newFakeGit(t, r)
	tt := newTester(g, g.SideView)
	g.Run(stashViewCommand)
	h.drain(t, func() bool { tt.Frame(); return tt.HasText(stashRowLabel) })
	tt.Key(0, ui.KeyEnter)
	h.drain(t, func() bool { tt.Frame(); return g.patchTabs[stashDiffViewID] != nil })
	view := newTester(g, g.patchTabs[stashDiffViewID].render)
	h.drain(t, func() bool { view.Frame(); return view.HasText("a.txt") })
	requireNoSignalWrites(t, tt)
	requireNoSignalWrites(t, view)
}

func TestOpeningAFileInACommitWritesNoSignalInABody(t *testing.T) {
	t.Parallel()
	ui.TakeTurn(t)
	cm := git.Commit{OID: "c1abc", Subject: "First change"}
	r := &fakeRepo{
		status:  &git.Status{Branch: "main", OID: "c1abc"},
		commits: []git.Commit{cm},
		files:   []git.ChangedFile{{Path: "Taskfile.yml", Status: 'A'}},
		shows:   map[string]string{"c1abc:Taskfile.yml": "version: 3\n"},
	}
	g, h := newFakeGit(t, r)
	g.openCommitTab(cm)
	view := newTester(g, g.patchTabs[commitViewPrefix+cm.OID].render)
	h.drain(t, func() bool { view.Frame(); return view.HasText(diffOfTaskfile) })
	requireNoSignalWrites(t, view)
}
