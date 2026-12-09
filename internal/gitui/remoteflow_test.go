package gitui

import (
	"fmt"
	"slices"
	"testing"

	"github.com/ZerGo0/editor/internal/git"
	"github.com/ZerGo0/editor/internal/settings"
)

var originRemote = git.Remote{Name: "origin", FetchURL: "git@host:a.git", PushURL: "git@host:a.git"}

func remoteGit(t *testing.T, st *git.Status, remotes ...git.Remote) (*Git, *fakeHost, *fakeRepo) {
	t.Helper()
	r := &fakeRepo{status: st, remotes: remotes, branches: []git.Branch{{Name: "main", Current: true}}}
	g, h := newFakeGit(t, r)
	g.SetSettings(DefaultSettings())
	return g, h, r
}

func (r *fakeRepo) setRemotes(g *Git, remotes ...git.Remote) {
	r.mu.Lock()
	r.remotes = remotes
	r.mu.Unlock()
	setSnapshot(g, func(s *snapshot) { s.remotes = remotes })
}

func setSnapshot(g *Git, edit func(*snapshot)) {
	snap := g.snap.Peek()
	edit(&snap)
	g.snap.Set(snap)
}

func aheadStatus(ahead, behind int) *git.Status {
	return &git.Status{Branch: "main", OID: "a", Upstream: "origin/main", Ahead: ahead, Behind: behind}
}

func (r *fakeRepo) callCount(s string) int {
	r.mu.Lock()
	defer r.mu.Unlock()
	return len(slices.DeleteFunc(slices.Clone(r.calls), func(c string) bool { return c != s }))
}

func TestFetchHonoursRemoteCount(t *testing.T) {
	g, h, r := remoteGit(t, aheadStatus(0, 0))
	g.Run("git.fetch")
	if !slices.Contains(h.notes, noRemotesToFetch) {
		t.Fatalf("notes %v", h.notes)
	}
	r.setRemotes(g, originRemote)
	g.Run("git.fetch")
	h.drain(t, func() bool { return r.called("fetch  prune false") && g.remoteTask() == nil })
	r.setRemotes(g, git.Remote{Name: "fork", FetchURL: "f"}, originRemote)
	g.Run("git.fetch")
	got := g.picker
	if !got.open.Peek() || got.placeholder != "Select a remote to fetch" || len(got.choices) != 3 || got.choices[0].label != "origin" || got.choices[2].label != "Fetch all remotes" {
		t.Fatalf("picker = %+v", got)
	}
	got.choices[2].run()
	h.drain(t, func() bool { return r.called("fetch all prune false") && g.remoteTask() == nil })
	g.Run("git.fetchPrune")
	h.drain(t, func() bool { return r.called("fetch  prune true") })
}

func TestPullUsesUpstreamAndWarnsWithoutRemotes(t *testing.T) {
	g, h, r := remoteGit(t, aheadStatus(0, 1))
	g.Run("git.pull")
	if !slices.Contains(h.notes, noRemotesToPull) {
		t.Fatalf("notes %v", h.notes)
	}
	setSnapshot(g, func(s *snapshot) { s.remotes = []git.Remote{originRemote} })
	g.Run("git.pullRebase")
	h.drain(t, func() bool { return r.called("pull") })
	if got := r.pulled; !got.Rebase || !got.Tags || got.Remote != "origin" || got.Branch != "main" || got.FFOnly {
		t.Fatalf("pull options = %+v", got)
	}
	if len(h.notes) != 1 {
		t.Fatalf("pull shows a toast: %v", h.notes)
	}
}

func TestPullAsksWhenTheBranchLooksRebased(t *testing.T) {
	g, h, r := remoteGit(t, aheadStatus(0, 1), originRemote)
	r.rebased = true
	h.choice = 2
	g.Run("git.pull")
	h.drain(t, func() bool { return len(h.questions()) == 1 })
	h.settle()
	if r.called("pull") || h.questions()[0] != "It looks like the current branch \"main\" might have been rebased. Are you sure you still want to pull into it?" {
		t.Fatalf("declined pull: %v %v", h.questions(), r.calls)
	}
	h.choice = pullAlwaysChoice
	g.Run("git.pull")
	h.drain(t, func() bool { return r.called("pull") && h.setting[settings.GitIgnoreRebaseWarning] == true })
}

func TestPullReplacesConflictingTags(t *testing.T) {
	g, h, r := remoteGit(t, aheadStatus(0, 1), originRemote)
	r.pullErr = &git.Error{Args: []string{"pull"}, Stderr: " ! [rejected]        v1         -> v1          (would clobber existing tag)\n"}
	h.choice = 1
	g.Run("git.pull")
	h.drain(t, func() bool { return r.called("fetch tags origin v1") && r.callCount("pull") == 2 })
	if h.setting[settings.GitReplaceTagsWhenPull] != true {
		t.Fatalf("setting = %v", h.setting)
	}
}

func TestSyncConfirmsAndPushesOnlyWhenAhead(t *testing.T) {
	g, h, r := remoteGit(t, aheadStatus(0, 2), originRemote)
	h.choice = confirmNeverAgain
	g.Run("git.sync")
	h.drain(t, func() bool { return r.called("pull") && h.setting[settings.GitConfirmSync] == false })
	h.settle()
	if r.called("push") || h.questions()[0] != "This action will pull and push commits from and to \"origin/main\"." {
		t.Fatalf("sync behind only: %v %v", h.questions(), r.calls)
	}
	setSnapshot(g, func(s *snapshot) { s.status = aheadStatus(3, 2) })
	g.SetSettings(Settings{ConfirmSync: false, PullTags: true})
	g.Run("git.sync")
	h.drain(t, func() bool { return r.called("push") })
	if r.pushed.Remote != "origin" || r.pushed.Branch != "main:main" || len(h.questions()) != 1 {
		t.Fatalf("push = %+v, asks %v", r.pushed, h.questions())
	}
}

func TestSyncWithoutUpstreamPushes(t *testing.T) {
	st := &git.Status{Branch: "feature", OID: "a"}
	g, h, r := remoteGit(t, st, originRemote)
	r.pushErr = fmt.Errorf("%w: boom", git.ErrNoUpstream)
	g.Run("git.sync")
	h.drain(t, func() bool { return len(h.questions()) == 1 })
	if h.questions()[0] != "The branch \"feature\" has no remote branch. Would you like to publish this branch?" {
		t.Fatalf("asks %v", h.questions())
	}
}

func TestPushPublishPromptAndDontAskAgain(t *testing.T) {
	st := &git.Status{Branch: "feature", OID: "a"}
	g, h, r := remoteGit(t, st, originRemote)
	r.pushErr = fmt.Errorf("%w: boom", git.ErrNoUpstream)
	h.choice = confirmNeverAgain
	g.Run("git.push")
	h.drain(t, func() bool { return r.callCount("push") == 2 && g.busy.Peek() == "" })
	if !r.pushed.SetUpstream || r.pushed.Remote != "origin" || r.pushed.Branch != "feature" {
		t.Fatalf("publish push = %+v", r.pushed)
	}
	r.pushErr = nil
	g.Run("git.push")
	h.drain(t, func() bool { return r.callCount("push") == 3 })
	if len(h.questions()) != 1 || len(h.notes) != 0 {
		t.Fatalf("asks %v notes %v", h.questions(), h.notes)
	}
}

func TestPushUsesUpstreamAndShowsNoToast(t *testing.T) {
	g, h, r := remoteGit(t, aheadStatus(1, 0), originRemote)
	g.Run("git.push")
	h.drain(t, func() bool { return r.called("push") })
	h.settle()
	if r.pushed.Remote != "origin" || r.pushed.Branch != "main:main" || r.pushed.Force != git.ForceNone || len(h.notes) != 0 {
		t.Fatalf("push = %+v notes %v", r.pushed, h.notes)
	}
}

func TestPushWithoutRemotesOffersAddRemote(t *testing.T) {
	g, h, _ := remoteGit(t, &git.Status{Branch: "main", OID: "a"})
	g.Run("git.push")
	if h.actions[noRemotesToPush] == nil {
		t.Fatalf("actions %v", h.actions)
	}
	g.Run("git.publish")
	if !slices.Contains(h.notes, noRemotesToPublish) {
		t.Fatalf("notes %v", h.notes)
	}
}

func (h *fakeHost) drainPush(t *testing.T, g *Git, r *fakeRepo) {
	t.Helper()
	h.drain(t, func() bool { return r.called("push") && g.busy.Peek() == "" })
}

func TestForcePushFollowsSettings(t *testing.T) {
	g, h, r := remoteGit(t, aheadStatus(1, 0), originRemote)
	g.Run("git.pushForce")
	if len(h.errs) != 1 || r.called("push") {
		t.Fatalf("force push allowed by default: %v", h.errs)
	}
	s := DefaultSettings()
	s.AllowForcePush = true
	g.SetSettings(s)
	h.choice = confirmNeverAgain
	g.Run("git.pushForce")
	h.drainPush(t, g, r)
	if r.pushed.Force != git.ForceWithLeaseIfIncludes || h.setting[settings.GitConfirmForcePush] != false {
		t.Fatalf("push = %+v settings %v", r.pushed, h.setting)
	}
	s.UseForcePushWithLease, s.ConfirmForcePush = false, false
	g.SetSettings(s)
	g.Run("git.pushForce")
	h.drain(t, func() bool { return r.callCount("push") == 2 })
	if r.pushed.Force != git.ForceAlways || len(h.questions()) != 1 {
		t.Fatalf("push = %+v asks %v", r.pushed, h.questions())
	}
}

func TestPushToPicksRemoteAndTagsPush(t *testing.T) {
	g, h, r := remoteGit(t, aheadStatus(1, 0), originRemote, git.Remote{Name: "fork", FetchURL: "f", PushURL: "f"})
	g.Run("git.pushTo")
	p := g.picker
	if p.placeholder != "Pick a remote to publish the branch \"main\" to:" || len(p.choices) != 3 || p.choices[2].label != addNewRemoteLabel {
		t.Fatalf("picker = %+v", p)
	}
	p.choices[1].run()
	h.drainPush(t, g, r)
	if r.pushed.Remote != "fork" || r.pushed.Branch != "main" || r.pushed.SetUpstream {
		t.Fatalf("push = %+v", r.pushed)
	}
	g.Run("git.pushTags")
	h.drain(t, func() bool { return r.callCount("push") == 2 })
	if !r.pushed.Tags {
		t.Fatalf("push tags = %+v", r.pushed)
	}
}

func TestPublishPicksRemoteWhenSeveral(t *testing.T) {
	st := &git.Status{Branch: "feature", OID: "a"}
	g, h, r := remoteGit(t, st, originRemote)
	g.Run("git.publish")
	h.drain(t, func() bool { return r.called("push") })
	if !r.pushed.SetUpstream || r.pushed.Remote != "origin" || r.pushed.Branch != "feature" {
		t.Fatalf("push = %+v", r.pushed)
	}
	setSnapshot(g, func(s *snapshot) { s.remotes = append(slices.Clone(s.remotes), git.Remote{Name: "fork", PushURL: "f"}) })
	g.Run("git.publish")
	if g.picker.placeholder != "Pick a remote to publish the branch \"feature\" to:" {
		t.Fatalf("picker = %+v", g.picker)
	}
}

func TestStatusBarTexts(t *testing.T) {
	st := aheadStatus(2, 3)
	st.Files = []git.FileStatus{{Path: "a", Index: 'M', WorkTree: ' '}, {Path: "b", Index: ' ', WorkTree: 'M'}}
	g, _, _ := remoteGit(t, st, originRemote)
	if got := g.statusLabel(); got != "main*+" {
		t.Fatalf("label = %q", got)
	}
	if got := g.syncStatusText(st); got != "3↓ 2↑" {
		t.Fatalf("sync text = %q", got)
	}
	for _, c := range []struct {
		ahead, behind int
		want          string
	}{
		{0, 0, "Synchronize Changes"},
		{0, 3, "Pull 3 commits from origin/main"},
		{2, 0, "Push 2 commits to origin/main"},
		{2, 3, "Pull 3 and push 2 commits between origin/main"},
	} {
		setSnapshot(g, func(s *snapshot) { s.status = aheadStatus(c.ahead, c.behind) })
		if got := g.syncTooltip(); got != c.want {
			t.Fatalf("tooltip(%d,%d) = %q, want %q", c.ahead, c.behind, got, c.want)
		}
	}
	if got := g.statusTooltip("x"); got == "x" {
		t.Fatalf("tooltip has no provider prefix: %q", got)
	}
}

func TestFetchRemotePickerShowsAndRuns(t *testing.T) {
	g, h, r := remoteGit(t, aheadStatus(0, 0))
	r.setRemotes(g, git.Remote{Name: "fork", FetchURL: "f"}, originRemote)
	tt := newTester(g, func() {})
	g.Run("git.fetch")
	tt.Frame()
	if err := tt.Click("Fetch all remotes"); err != nil {
		t.Fatalf("the remote picker is not shown: %v; texts %q", err, tt.Texts())
	}
	h.drain(t, func() bool { return r.called("fetch all prune false") && g.remoteTask() == nil })
}
