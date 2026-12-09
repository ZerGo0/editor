package gitui

import (
	"context"
	"errors"
	"slices"
	"testing"

	"github.com/ZerGo0/editor/internal/git"
)

func TestDirtyCheckoutMigratesChanges(t *testing.T) {
	r := &fakeRepo{
		status:      statusOf(git.FileStatus{Path: "a.go", Index: '.', WorkTree: 'M'}),
		branches:    []git.Branch{{Name: "main", Current: true}, {Name: "feature"}},
		stashes:     []git.Stash{{Index: 0, Message: "WIP"}},
		checkoutErr: errors.New("error: Your local changes would be overwritten by checkout.\nPlease commit your changes or stash them before you switch branches."),
	}
	g, h := newFakeGit(t, r)
	h.choice = 1
	h.answer = "wip"
	g.checkoutRef("feature", false)
	want := []string{"checkout feature", `stash "wip" untracked true staged false`, "checkout feature", "stash apply -1 pop true"}
	h.drain(t, func() bool { return slices.Equal(r.log(), want) })
	if len(h.questions()) != 1 || h.questions()[0] != dirtyCheckoutMessage {
		t.Fatalf("asks = %v", h.questions())
	}
	if len(h.notes) != 0 {
		t.Fatalf("toasts = %v", h.notes)
	}
}

func TestStashChecksForChangesBeforeAsking(t *testing.T) {
	r := &fakeRepo{status: &git.Status{Branch: "main", OID: "a"}}
	g, h := newFakeGit(t, r)
	g.Run("git.stash")
	if len(h.asked) != 0 || len(h.notes) != 1 || h.notes[0] != noChangesMessage {
		t.Fatalf("asked %v, notes %v", h.asked, h.notes)
	}
	g.Run("git.stashStaged")
	if len(h.asked) != 0 || h.notes[1] != noStagedMessage {
		t.Fatalf("asked %v, notes %v", h.asked, h.notes)
	}
}

func TestStashVariantsAskForAMessageAndSavePrompt(t *testing.T) {
	r := &fakeRepo{status: &git.Status{Branch: "main", OID: "a", Files: []git.FileStatus{{Path: "a.go", Index: '.', WorkTree: 'M'}, {Path: "new.go", Index: '?', WorkTree: '?'}, {Path: "s.go", Index: 'M', WorkTree: '.'}}}}
	g, h := newFakeGit(t, r)
	h.answer = "msg"
	g.Run("git.stashIncludeUntracked")
	h.drain(t, func() bool { return r.called(`stash "msg" untracked true staged false`) })
	g.Run("git.stashStaged")
	h.drain(t, func() bool { return r.called(`stash "msg" untracked false staged true`) })
	if h.asked[0] != stashMessagePrompt {
		t.Fatalf("prompt = %q", h.asked[0])
	}
	h.unsaved = []string{g.paths.abs("s.go"), g.paths.abs("a.go")}
	h.choice = 0
	g.Run("git.stash")
	h.drain(t, func() bool { return r.called(`stash "msg" untracked false staged false`) })
	if len(h.questions()) != 1 || h.questions()[0] != "The following file has unsaved changes which won't be included in the stash if you proceed: s.go." || !slices.Equal(h.saved, []string{g.paths.abs("s.go")}) {
		t.Fatalf("asks %v, saved %v", h.questions(), h.saved)
	}
}

func TestStashPickersAndDropTexts(t *testing.T) {
	r := &fakeRepo{status: &git.Status{Branch: "main", OID: "a"}, stashes: []git.Stash{{Index: 0, Message: "WIP on main"}, {Index: 1, Message: "On main: two"}}}
	g, h := newFakeGit(t, r)
	g.Run("git.stashPopLatest")
	h.drain(t, func() bool { return r.called("stash apply -1 pop true") })
	g.Run("git.stashDropAll")
	h.drain(t, func() bool { return r.called("stash clear") })
	want := "Are you sure you want to drop ALL stashes? There are 2 stashes that will be subject to pruning, and MAY BE IMPOSSIBLE TO RECOVER."
	if len(h.questions()) != 1 || h.questions()[0] != want {
		t.Fatalf("asks = %v", h.questions())
	}
	g.dropStash(r.stashes[1])
	h.drain(t, func() bool { return r.called("stash drop 1") })
	if h.questions()[1] != "Are you sure you want to drop the stash: On main: two?" {
		t.Fatalf("asks = %v", h.questions())
	}
	r.stashes = nil
	g.Run("git.stashApplyLatest")
	h.drain(t, func() bool { return len(h.notes) == 1 })
	if h.notes[0] != noStashesMessage {
		t.Fatalf("notes = %v", h.notes)
	}
}

func TestDeleteBranchDoesNotAskUnlessUnmerged(t *testing.T) {
	r := &fakeRepo{status: &git.Status{Branch: "main", OID: "a"}}
	g, h := newFakeGit(t, r)
	g.deleteBranch("old")
	h.drain(t, func() bool { return r.called("delete old force false") })
	h.settle()
	if len(h.questions()) != 0 || len(h.notes) != 0 {
		t.Fatalf("asks %v, notes %v", h.questions(), h.notes)
	}
	r.unmerged = true
	g.deleteBranch("topic")
	h.drain(t, func() bool { return r.called("delete topic force true") })
	if len(h.questions()) != 1 || h.questions()[0] != `The branch "topic" is not fully merged. Delete anyway?` {
		t.Fatalf("asks = %v", h.questions())
	}
}

func TestRemoteBranchDeleteUsesPushDelete(t *testing.T) {
	r := &fakeRepo{status: &git.Status{Branch: "main", OID: "a"}}
	g, h := newFakeGit(t, r)
	g.deleteRemoteBranch("origin/old")
	h.drain(t, func() bool { return r.called("delete remote origin old") })
	if len(h.questions()) != 0 {
		t.Fatalf("asks = %v", h.questions())
	}
}

func TestCheckoutRemoteBranchReusesTheTrackingBranch(t *testing.T) {
	r := &fakeRepo{status: &git.Status{Branch: "main", OID: "a"}, branches: []git.Branch{
		{Name: "main", Current: true}, {Name: "feature", Upstream: "origin/feature"}, {Name: "origin/feature", Remote: true, OID: "f1"}, {Name: "origin/other", Remote: true, OID: "o1"},
	}}
	g, h := newFakeGit(t, r)
	g.checkoutEntry(branchEntry{kind: kindRemote, name: "origin/feature", branch: r.branches[2]}, false)
	h.drain(t, func() bool { return r.called("checkout feature") })
	g.checkoutEntry(branchEntry{kind: kindRemote, name: "origin/other", branch: r.branches[3]}, false)
	h.drain(t, func() bool { return r.called("track origin/other") })
	g.checkoutEntry(branchEntry{kind: kindRemote, name: "origin/other", branch: r.branches[3]}, true)
	h.drain(t, func() bool { return r.called("detach o1") })
}

func TestCheckoutPickerKeepsCommandsAndPrefillsTheName(t *testing.T) {
	r := &fakeRepo{status: &git.Status{Branch: "main", OID: "a"}, branches: []git.Branch{{Name: "main", Current: true}}}
	g, h := newFakeGit(t, r)
	cmds := g.checkoutCommands("my topic")
	if len(cmds) != 3 || cmds[0].label != "Create new branch..." || cmds[1].label != "Create new branch from..." || cmds[2].label != "Checkout detached..." {
		t.Fatalf("commands = %+v", cmds)
	}
	cmds[0].run()
	h.drain(t, func() bool { return r.called("branch my-topic from HEAD checkout true") })
	if len(h.asked) != 0 {
		t.Fatalf("prompted despite a typed name: %v", h.asked)
	}
}

func TestInitUsesTheDefaultBranchName(t *testing.T) {
	r := &fakeRepo{dir: tempDir(t), status: testStatus()}
	h := newFakeHost(r.dir)
	g := newGit(h, deps{
		available: func() bool { return true },
		open:      func(context.Context, string, string) (repo, error) { return nil, git.ErrNotRepo },
		initRepo:  func(_ context.Context, _, branch string) error { r.record("init " + branch); return nil },
		watch:     func(context.Context, string, func()) {},
	})
	t.Cleanup(g.Close)
	h.drain(t, func() bool { return g.phase.Peek() == phaseNoRepo })
	g.Run("git.init")
	h.drain(t, func() bool { return r.called("init main") })
	if len(h.notes) != 0 {
		t.Fatalf("toasts = %v", h.notes)
	}
}
