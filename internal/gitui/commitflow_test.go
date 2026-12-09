package gitui

import (
	"path/filepath"
	"slices"
	"testing"

	"github.com/ZerGo0/editor/internal/git"
	"github.com/ZerGo0/editor/internal/settings"
	"github.com/egoist/mygo/ui"
)

const noStagedChanges = "There are no staged changes to commit."

var untrackedNew = git.FileStatus{Path: "new.go", Index: '?', WorkTree: '?'}

func unstagedStatus() *git.Status {
	return statusOf(git.FileStatus{Path: "work.go", Index: '.', WorkTree: 'M'}, untrackedNew)
}

func stagedStatus() *git.Status {
	return statusOf(git.FileStatus{Path: "staged.go", Index: 'M', WorkTree: '.'}, untrackedNew)
}

func TestCommitSuggestsStagingAllChanges(t *testing.T) {
	t.Parallel()
	ui.TakeTurn(t)
	r := &fakeRepo{status: unstagedStatus()}
	g, h := newFakeGit(t, r)
	g.commit.message.Set("feat: all")
	g.startCommit(commitOpts{})
	h.drain(t, func() bool { return r.called("commit") })
	if !r.called("stage all tracked false") || !slices.Equal(h.questions(), []string{noStagedChanges}) || h.setting != nil {
		t.Fatalf("calls %v, asks %v, settings %v", r.calls, h.questions(), h.setting)
	}
	if g.commit.message.Peek() != "" || g.commit.history[0] != "feat: all" {
		t.Fatalf("message %q, history %v", g.commit.message.Peek(), g.commit.history)
	}
}

func TestSmartCommitNeverAndAlways(t *testing.T) {
	t.Parallel()
	ui.TakeTurn(t)
	r := &fakeRepo{status: unstagedStatus()}
	g, h := newFakeGit(t, r)
	g.commit.message.Set("feat: all")
	h.choice = smartCommitNever
	g.startCommit(commitOpts{})
	h.drain(t, func() bool { return h.setting[settings.GitSuggestSmartCommit] == false })
	h.settle()
	if r.called("commit") {
		t.Fatal("Never must not commit")
	}
	h.choice = smartCommitAlways
	g.startCommit(commitOpts{})
	h.drain(t, func() bool { return r.called("commit") })
	if h.setting[settings.GitEnableSmartCommit] != true {
		t.Fatalf("settings %v", h.setting)
	}
}

func TestSmartCommitTrackedStagesTrackedFilesOnly(t *testing.T) {
	t.Parallel()
	ui.TakeTurn(t)
	r := &fakeRepo{status: unstagedStatus()}
	g, h := newFakeGit(t, r)
	s := DefaultSettings()
	s.SmartCommit, s.SmartCommitTracked = true, true
	g.SetSettings(s)
	g.commit.message.Set("fix: tracked")
	g.startCommit(commitOpts{})
	h.drain(t, func() bool { return r.called("commit") })
	if !r.called("stage all tracked true") || len(h.questions()) != 0 {
		t.Fatalf("calls %v, asks %v", r.calls, h.questions())
	}
}

func TestNoChangesOffersAnEmptyCommit(t *testing.T) {
	t.Parallel()
	ui.TakeTurn(t)
	r := &fakeRepo{status: &git.Status{Branch: "main", OID: "c1"}}
	g, h := newFakeGit(t, r)
	g.commit.message.Set("chore: empty")
	g.startCommit(commitOpts{})
	create := h.actions[noChangesToCommit]
	if create == nil || r.called("commit") {
		t.Fatalf("actions %v, calls %v", h.actions, r.calls)
	}
	create()
	h.drain(t, func() bool { return r.called("commit") })
	if !r.commitOK.AllowEmpty {
		t.Fatalf("options %+v", r.commitOK)
	}
}

func TestAmendWithoutChangesUsesTheEditor(t *testing.T) {
	t.Parallel()
	ui.TakeTurn(t)
	r := &fakeRepo{status: &git.Status{Branch: "main", OID: "c1"}}
	g, h := newFakeGit(t, r)
	g.startCommit(commitOpts{amend: true})
	h.drain(t, func() bool { return r.called("commit") })
	if !r.commitOK.Amend || r.commitOK.Message != "" || r.commitOK.Edit == nil || len(h.actions) != 0 {
		t.Fatalf("options %+v, actions %v", r.commitOK, h.actions)
	}
	path := filepath.Join(r.dir, ".git", "COMMIT_EDITMSG")
	edited := make(chan bool)
	go func() { edited <- r.commitOK.Edit(path) }()
	h.drain(t, func() bool { return len(h.edited) == 1 })
	if !<-edited || h.edited[0] != path {
		t.Fatalf("edited %v", h.edited)
	}
}

func TestCommitAndPushRunsOnceAndForgetsThePostCommand(t *testing.T) {
	t.Parallel()
	ui.TakeTurn(t)
	r := &fakeRepo{status: stagedStatus(), remotes: []git.Remote{originRemote}}
	g, h := newFakeGit(t, r)
	g.commit.message.Set("feat: push")
	g.startCommit(commitOpts{post: postPush})
	h.drain(t, func() bool { return r.called("push") })
	if g.primaryPost() != postNone || r.called("stage all tracked false") {
		t.Fatalf("post %v, calls %v", g.primaryPost(), r.calls)
	}
}

func TestPrimaryButtonFollowsThePostCommitSetting(t *testing.T) {
	g, _ := newFakeGit(t, &fakeRepo{status: stagedStatus()})
	s := DefaultSettings()
	s.PostCommit = PostCommitSync
	g.SetSettings(s)
	tt := newTester(g, g.SideView)
	if !tt.HasText(commitSyncLabel) {
		t.Fatalf("texts = %v", tt.Texts())
	}
}

func TestSavePromptSavesAndStagesStagedFiles(t *testing.T) {
	t.Parallel()
	ui.TakeTurn(t)
	r := &fakeRepo{status: stagedStatus()}
	r.dir = tempDir(t)
	h := newFakeHost(r.dir)
	h.unsaved = []string{filepath.Join(r.dir, "staged.go"), filepath.Join(r.dir, "other.go")}
	g, _ := newFakeGitOn(t, r, h)
	g.commit.message.Set("fix: saved")
	g.startCommit(commitOpts{})
	h.drain(t, func() bool { return r.called("commit") })
	if !slices.Equal(h.saved, h.unsaved[:1]) || !r.called("stage staged.go") {
		t.Fatalf("saved %v, calls %v", h.saved, r.calls)
	}
}

func TestNoVerifyNeedsTheSettingAndConfirms(t *testing.T) {
	t.Parallel()
	ui.TakeTurn(t)
	r := &fakeRepo{status: stagedStatus()}
	g, h := newFakeGit(t, r)
	g.commit.message.Set("fix: hooks")
	g.startCommit(commitOpts{noVerify: true})
	if len(h.errs) != 1 || r.called("commit") {
		t.Fatalf("errors %v", h.errs)
	}
	s := DefaultSettings()
	s.AllowNoVerifyCommit = true
	g.SetSettings(s)
	h.choice = confirmNeverAgain
	g.startCommit(commitOpts{noVerify: true})
	h.drain(t, func() bool { return r.called("commit") })
	if !r.commitOK.NoVerify || h.setting[settings.GitConfirmNoVerifyCommit] != false {
		t.Fatalf("options %+v, settings %v", r.commitOK, h.setting)
	}
}

func TestUndoLastCommitRestoresTheMessage(t *testing.T) {
	t.Parallel()
	ui.TakeTurn(t)
	r := &fakeRepo{status: &git.Status{Branch: "main", OID: "c2"}, commits: []git.Commit{{OID: "c2", Parents: []string{"c1"}, Subject: "feat: x", Body: "body"}}}
	g, h := newFakeGit(t, r)
	g.Run(undoCommitCommand)
	h.drain(t, func() bool { return r.called("reset c1") && g.commit.message.Peek() == "feat: x\n\nbody" })
}

func TestCommitEmptyConfirms(t *testing.T) {
	t.Parallel()
	ui.TakeTurn(t)
	r := &fakeRepo{status: &git.Status{Branch: "main", OID: "c1"}}
	g, h := newFakeGit(t, r)
	g.commit.message.Set("chore: empty")
	h.choice = confirmNeverAgain
	g.Run("git.commitEmpty")
	h.drain(t, func() bool { return r.called("commit") })
	if !r.commitOK.AllowEmpty || h.setting[settings.GitConfirmEmptyCommits] != false {
		t.Fatalf("options %+v, settings %v", r.commitOK, h.setting)
	}
}
