package gitui

import (
	"context"
	"fmt"
	"os"
	"path/filepath"
	"slices"
	"testing"

	"github.com/ZerGo0/editor/internal/git"
	"github.com/ZerGo0/editor/internal/testutil"
	"github.com/egoist/mygo"
)

const fetchLine = "Receiving objects:  50% (1/2)"

type slowRepo struct {
	*fakeRepo
	release chan struct{}
}

func (r *slowRepo) Fetch(ctx context.Context, _ string, _ bool, progress func(string)) error {
	progress(fetchLine)
	<-ctx.Done()
	return fmt.Errorf("git fetch: %w", ctx.Err())
}

func (r *slowRepo) Commit(ctx context.Context, o git.CommitOptions) (string, error) {
	<-r.release
	return r.fakeRepo.Commit(ctx, o)
}

func newSlowGit(t *testing.T) (*Git, *fakeHost, *slowRepo) {
	t.Helper()
	st := testStatus()
	st.Files = st.Files[:4]
	r := &slowRepo{fakeRepo: &fakeRepo{dir: tempDir(t), status: st, remotes: []git.Remote{originRemote}, branches: []git.Branch{{Name: "main", Current: true}}}, release: make(chan struct{})}
	h := newFakeHost(r.dir)
	g := newGit(h, deps{
		available: func() bool { return true },
		open:      func(context.Context, string, string) (repo, error) { return r, nil },
		watch:     func(context.Context, string, func()) {},
		ask:       func(*mygo.Window, question) int { return 0 },
	})
	t.Cleanup(g.Close)
	h.drain(t, func() bool { return g.ready() && g.status() != nil })
	return g, h, r
}

func TestFetchRunsInBackgroundAndCancelsQuietly(t *testing.T) {
	g, h, _ := newSlowGit(t)
	g.Run("git.fetch")
	h.drain(t, func() bool { return len(g.tasks.Peek()) == 1 && g.tasks.Peek()[0].progress.Get().phase != "" })
	tk := g.tasks.Peek()[0]
	if got := tk.label(); got != "Fetch: Receiving objects 50%" {
		t.Errorf("label = %q", got)
	}
	if got := tk.statusText(); got != "Fetch 45%" {
		t.Errorf("status text = %q", got)
	}
	if reason := g.blocked(op{banner: true}); reason != "" {
		t.Errorf("commit is blocked during a fetch: %q", reason)
	}
	g.Run("git.pull")
	if !slices.Contains(h.notes, "Fetch is still running.") {
		t.Errorf("pull during a fetch: notes %v", h.notes)
	}
	tt := newTester(g, g.SideView)
	if err := tt.Click("Cancel Fetch"); err != nil {
		t.Fatal(err)
	}
	h.drain(t, func() bool { return len(g.tasks.Peek()) == 0 })
	h.settle()
	if len(h.errs) > 0 {
		t.Errorf("a cancelled fetch shows errors: %v", h.errs)
	}
}

func TestCancelCommandStopsTheRunningFetch(t *testing.T) {
	g, h, _ := newSlowGit(t)
	g.Run(cancelCommand)
	if !slices.Contains(h.notes, "No Git operation that can be cancelled is running.") {
		t.Errorf("notes %v", h.notes)
	}
	g.Run("git.fetch")
	h.drain(t, func() bool { return len(g.tasks.Peek()) == 1 })
	g.Run(cancelCommand)
	h.drain(t, func() bool { return len(g.tasks.Peek()) == 0 })
}

func TestCommitShowsBusyWhileHooksRun(t *testing.T) {
	g, h, r := newSlowGit(t)
	g.commit.message.Set("Fix")
	g.startCommit(commitOpts{})
	if g.busy.Get() != "Commit" {
		t.Fatalf("busy = %q, want Commit", g.busy.Get())
	}
	tt := newTester(g, g.SideView)
	if _, ok := tt.AccessNamed("Commit..."); !ok {
		t.Error("no progress bar while the commit runs")
	}
	if reason := g.blocked(op{banner: true}); reason != "Commit is still running." {
		t.Errorf("commit blocker = %q", reason)
	}
	close(r.release)
	h.drain(t, func() bool { return g.busy.Get() == "" && g.commit.message.Get() == "" })
}

func TestFailedOpShowsDescribedError(t *testing.T) {
	g, h, _ := newSlowGit(t)
	g.do(op{title: "Commit", banner: true, run: func(context.Context, repo, func(string)) (git.OpResult, error) {
		return git.OpResult{}, &git.Error{Args: []string{"commit"}, ExitCode: 1, Stderr: "lint: checking\nlint: 3 problems found"}
	}})
	h.drain(t, func() bool { return len(h.errs) > 0 })
	if got := h.errs[0]; got != "Commit failed: lint: checking\nlint: 3 problems found" {
		t.Errorf("error = %q", got)
	}
}

type cloneHost struct {
	*fakeHost
	parent string
}

func (h *cloneHost) PickFolder(string) (string, error) { return h.parent, nil }
func (h *cloneHost) OpenFolder(root string, newWindow bool) {
	if !newWindow {
		root = "here:" + root
	}
	h.opened = append(h.opened, root)
}

func TestCloneRepositoryOffersToOpenTheClone(t *testing.T) {
	src := newTempRepo(t)
	testutil.WriteFile(t, filepath.Join(src, "a.txt"), "a")
	commitAll(t, src, "first")
	h := &cloneHost{fakeHost: newFakeHost(tempDir(t)), parent: tempDir(t)}
	h.answer = "git clone file://" + src
	h.choice = 1
	g := newGit(h, deps{available: func() bool { return false }, ask: func(_ *mygo.Window, q question) int { return h.choose(q) }})
	t.Cleanup(g.Close)
	if !g.Run(cloneCommand) {
		t.Fatal("clone not handled without a repository")
	}
	dest := filepath.Join(h.parent, filepath.Base(src))
	waitOpened := func(n int) { h.drain(t, func() bool { return len(h.opened) >= n || len(h.errs) > 0 }) }
	waitOpened(1)
	if len(h.opened) != 1 || h.opened[0] != dest || len(h.questions()) != 1 || h.questions()[0] != cloneOpenMessage {
		t.Fatalf("opened %v, asks %v, errors %v", h.opened, h.questions(), h.errs)
	}
	if _, err := os.Stat(filepath.Join(dest, "a.txt")); err != nil {
		t.Fatal(err)
	}
	g.startClone(h.answer[len("git clone "):], h.parent, false)
	waitOpened(2)
	if h.opened[1] != dest+"-1" {
		t.Fatalf("second clone opened %v, want the suffixed folder", h.opened)
	}
}

func TestNoGitChecksAgain(t *testing.T) {
	r := &fakeRepo{dir: tempDir(t), status: testStatus()}
	h := newFakeHost(r.dir)
	installed := false
	g := newGit(h, deps{
		available: func() bool { return installed },
		open:      func(context.Context, string, string) (repo, error) { return r, nil },
		watch:     func(context.Context, string, func()) {},
	})
	t.Cleanup(g.Close)
	h.drain(t, func() bool { return g.phase.Get() == phaseNoGit })
	installed = true
	tt := newTester(g, g.SideView)
	if err := tt.Click("Check Again"); err != nil {
		t.Fatal(err)
	}
	h.drain(t, func() bool { return g.ready() })
}
