package gitui

import (
	"context"
	"errors"
	"fmt"
	"os"
	"path/filepath"
	"slices"
	"strings"
	"sync"
	"testing"
	"time"

	"github.com/ZerGo0/editor/internal/git"
	"github.com/ZerGo0/editor/internal/host"
	"github.com/ZerGo0/editor/internal/testutil"
	"github.com/egoist/mygo"

	"github.com/egoist/mygo/ui/editor"
)

const drainTimeout = 5 * time.Second

func TestMain(m *testing.M) {
	cleanup, err := testutil.IsolateGit("gitui-home")
	if err != nil {
		os.Exit(1)
	}
	code := m.Run()
	cleanup()
	os.Exit(code)
}

func statusOf(files ...git.FileStatus) *git.Status {
	return &git.Status{Branch: "main", OID: "a", Upstream: "origin/main", Files: files}
}

func repoWith(t *testing.T, files ...git.FileStatus) (*Git, *fakeHost, *fakeRepo) {
	t.Helper()
	r := &fakeRepo{status: statusOf(files...)}
	g, h := newFakeGit(t, r)
	return g, h, r
}

func tempDir(t testing.TB) string {
	t.Helper()
	dir, err := filepath.EvalSymlinks(t.TempDir())
	if err != nil {
		t.Fatal(err)
	}
	return dir
}

func newTempRepo(t testing.TB) string {
	t.Helper()
	dir := tempDir(t)
	testutil.RunGit(t, dir, "init", "--quiet")
	return dir
}

func commitAll(t testing.TB, dir, msg string) {
	t.Helper()
	testutil.RunGit(t, dir, "add", "-A")
	testutil.RunGit(t, dir, "commit", "--quiet", "-m", msg)
}

type fakeHost struct {
	host.MemoryState
	root     string
	updates  chan func()
	mu       sync.Mutex
	notes    []string
	errs     []string
	views    map[string]string
	asked    []string
	answer   string
	onAsk    func(submit func(string) error)
	buffers  map[string]*editor.Buffer
	active   string
	editor   *editor.State
	opened   []string
	lines    []int
	viewID   string
	scmOn    bool
	choice   int
	asks     []string
	actions  map[string]func()
	unsaved  []string
	saved    []string
	setting  map[string]any
	edited   []string
	revealed []string
	edits    map[string]string
}

func newFakeHost(root string) *fakeHost {
	return &fakeHost{root: root, updates: make(chan func(), 256), views: map[string]string{}, buffers: map[string]*editor.Buffer{}, edits: map[string]string{}}
}

func (h *fakeHost) RootDir() string      { return h.root }
func (h *fakeHost) Window() *mygo.Window { return nil }
func (h *fakeHost) Update(fn func())     { h.updates <- fn }
func (h *fakeHost) OpenAt(path string, line, _ int) {
	h.opened, h.lines = append(h.opened, path), append(h.lines, line)
}
func (h *fakeHost) ActiveViewID() string           { return h.viewID }
func (h *fakeHost) SourceControlFocused() bool     { return h.scmOn }
func (h *fakeHost) CloseView(id string)            { delete(h.views, id) }
func (h *fakeHost) SaveAllFiles() bool             { return true }
func (h *fakeHost) ActivePath() string             { return h.active }
func (h *fakeHost) ActiveEditor() *editor.State    { return h.editor }
func (h *fakeHost) UserDataDir() string            { return h.root }
func (h *fakeHost) Buffer(p string) *editor.Buffer { return h.buffers[p] }

func (h *fakeHost) OpenView(id, title string, _ func()) { h.views[id] = title }

func (h *fakeHost) OpenViewWith(id, title string, view func(), _, _ bool, edits string) {
	h.OpenView(id, title, view)
	h.edits[id] = edits
}

func (h *fakeHost) Language(string, string) *editor.Language { return nil }
func (h *fakeHost) ConfigureEditor(*editor.State, string)    {}
func (h *fakeHost) ConfigureDiff(*editor.DiffState, string)  {}

func (h *fakeHost) Notify(text string) {
	h.mu.Lock()
	defer h.mu.Unlock()
	h.notes = append(h.notes, text)
}

func (h *fakeHost) ShowError(title string, err error) {
	h.mu.Lock()
	defer h.mu.Unlock()
	h.errs = append(h.errs, title+": "+err.Error())
}

func (h *fakeHost) Ask(title, _, _ string, submit func(string) error) {
	h.asked = append(h.asked, title)
	if h.onAsk != nil {
		h.onAsk(submit)
		return
	}
	if h.answer != "" {
		_ = submit(h.answer)
	}
}

func (h *fakeHost) NotifyAction(title, _, _ string, onAction func()) {
	if h.actions == nil {
		h.actions = map[string]func(){}
	}
	h.actions[title] = onAction
}

func (h *fakeHost) UnsavedFiles() []string { return h.unsaved }

func (h *fakeHost) SaveFiles(paths []string) bool {
	h.saved = append(h.saved, paths...)
	return true
}

func (h *fakeHost) UpdateSetting(key string, value any) {
	if h.setting == nil {
		h.setting = map[string]any{}
	}
	h.setting[key] = value
}

func (h *fakeHost) EditCommitMessage(path string, done func()) {
	h.edited = append(h.edited, path)
	done()
}

func (h *fakeHost) RevealInExplorer(path string) { h.revealed = append(h.revealed, path) }

func (h *fakeHost) ShowSourceControl() {}

func (h *fakeHost) choose(q question) int {
	h.mu.Lock()
	defer h.mu.Unlock()
	h.asks = append(h.asks, q.message)
	return h.choice
}

func (h *fakeHost) questions() []string {
	h.mu.Lock()
	defer h.mu.Unlock()
	return slices.Clone(h.asks)
}

func (h *fakeHost) drain(t testing.TB, done func() bool) {
	t.Helper()
	deadline := time.After(drainTimeout)
	for !done() {
		select {
		case fn := <-h.updates:
			fn()
		case <-deadline:
			t.Fatalf("condition not met in time; errors: %v", h.errs)
		}
	}
}

func (h *fakeHost) settle() {
	for {
		select {
		case fn := <-h.updates:
			fn()
		case <-time.After(50 * time.Millisecond):
			return
		}
	}
}

func (f *fakeRepo) DiffWorkTree(context.Context, ...string) ([]git.FileDiff, error) { return nil, nil }

func (f *fakeRepo) DiffStaged(context.Context, ...string) ([]git.FileDiff, error) { return nil, nil }

func (f *fakeRepo) DiffCommits(context.Context, string, string, ...string) ([]git.FileDiff, error) {
	return nil, nil
}

type fakeRepo struct {
	repo
	dir      string
	mu       sync.Mutex
	status   *git.Status
	branches []git.Branch
	commits  []git.Commit
	files    []git.ChangedFile
	tags     []git.Tag
	calls    []string
	commitOK git.CommitOptions
	shows    map[string]string
	remotes  []git.Remote
	versions [3]string
	conflict []git.ConflictFile
	blame    []git.BlameLine
	pushed   git.PushOptions
	pulled   git.PullOptions
	pullErr  error
	pushErr  error
	rebased  bool
	patches  []string
	trash    []string
	trashErr error

	stashes     []git.Stash
	unmerged    bool
	checkoutErr error
	watching    bool
}

func (r *fakeRepo) record(s string) {
	r.mu.Lock()
	defer r.mu.Unlock()
	r.calls = append(r.calls, s)
}

func (r *fakeRepo) called(s string) bool {
	r.mu.Lock()
	defer r.mu.Unlock()
	for _, c := range r.calls {
		if c == s {
			return true
		}
	}
	return false
}

func (r *fakeRepo) WorkDir() string { return r.dir }
func (r *fakeRepo) MetaDir() string { return filepath.Join(r.dir, ".git") }

func (r *fakeRepo) Status(context.Context) (*git.Status, error) {
	r.mu.Lock()
	defer r.mu.Unlock()
	return r.status, nil
}

func (r *fakeRepo) State(context.Context) (git.RepoState, error) { return git.RepoState{}, nil }

func (r *fakeRepo) Branches(context.Context) ([]git.Branch, error) { return r.branches, nil }

func (r *fakeRepo) Remotes(context.Context) ([]git.Remote, error) {
	r.mu.Lock()
	defer r.mu.Unlock()
	return r.remotes, nil
}

func (r *fakeRepo) Tags(context.Context) ([]git.Tag, error) { return r.tags, nil }

func (r *fakeRepo) Log(_ context.Context, o git.LogOptions) ([]git.Commit, error) {
	if len(o.Revs) == 1 {
		for _, c := range r.commits {
			if strings.HasPrefix(c.OID, o.Revs[0]) {
				return []git.Commit{c}, nil
			}
		}
	}
	if o.Skip >= len(r.commits) {
		return nil, nil
	}
	end := len(r.commits)
	if o.Max > 0 {
		end = min(end, o.Skip+o.Max)
	}
	return r.commits[o.Skip:end], nil
}

func (r *fakeRepo) CommitFiles(context.Context, string) ([]git.ChangedFile, error) {
	return r.files, nil
}

func (r *fakeRepo) BranchesContaining(context.Context, string) ([]string, error) {
	return []string{"main"}, nil
}

func (r *fakeRepo) trashed(path string) error {
	r.mu.Lock()
	defer r.mu.Unlock()
	r.trash = append(r.trash, path)
	return r.trashErr
}

func (r *fakeRepo) Remove(_ context.Context, paths ...string) error {
	r.record("remove " + strings.Join(paths, ","))
	return nil
}

func (r *fakeRepo) Discard(_ context.Context, paths ...string) error {
	r.record("discard " + strings.Join(paths, ","))
	return nil
}

func (r *fakeRepo) UnstageFiles(_ context.Context, paths ...string) error {
	if len(paths) > 0 {
		r.record("unstage " + strings.Join(paths, ","))
	}
	return nil
}

func (r *fakeRepo) DiscardUntracked(_ context.Context, paths ...string) error {
	r.record("clean " + strings.Join(paths, ","))
	return nil
}

func (r *fakeRepo) StageFiles(_ context.Context, paths ...string) error {
	r.record("stage " + strings.Join(paths, ","))
	return nil
}

func (r *fakeRepo) Commit(_ context.Context, o git.CommitOptions) (string, error) {
	r.mu.Lock()
	r.commitOK = o
	r.mu.Unlock()
	r.record("commit")
	return "abcdef1234567890", nil
}

func (r *fakeRepo) StageAll(_ context.Context, trackedOnly bool) error {
	r.record(fmt.Sprintf("stage all tracked %t", trackedOnly))
	return nil
}

func (r *fakeRepo) Reset(_ context.Context, rev string, _ git.ResetMode) error {
	r.record("reset " + rev)
	return nil
}

func (r *fakeRepo) UndoRootCommit(context.Context) error {
	r.record("undo root")
	return nil
}

func (r *fakeRepo) CreateBranch(_ context.Context, name, start string, checkout bool) error {
	r.record(fmt.Sprintf("branch %s from %s checkout %t", name, start, checkout))
	return nil
}

func (r *fakeRepo) Checkout(_ context.Context, ref string, _ bool) error {
	r.record("checkout " + ref)
	r.mu.Lock()
	defer r.mu.Unlock()
	err := r.checkoutErr
	r.checkoutErr = nil
	return err
}

func (r *fakeRepo) CheckoutDetached(_ context.Context, ref string) error {
	r.record("detach " + ref)
	return nil
}

func (r *fakeRepo) CheckoutNewTracking(_ context.Context, name string) error {
	r.record("track " + name)
	return nil
}

func (r *fakeRepo) Stashes(context.Context) ([]git.Stash, error) { return r.stashes, nil }

func (r *fakeRepo) StashPush(_ context.Context, message string, untracked, staged bool, _ ...string) (bool, error) {
	r.record(fmt.Sprintf("stash %q untracked %t staged %t", message, untracked, staged))
	return true, nil
}

func (r *fakeRepo) StashApply(_ context.Context, index int, pop bool) (git.OpResult, error) {
	r.record(fmt.Sprintf("stash apply %d pop %t", index, pop))
	return git.OpResult{}, nil
}

func (r *fakeRepo) StashDrop(_ context.Context, index int) error {
	r.record(fmt.Sprintf("stash drop %d", index))
	return nil
}

func (r *fakeRepo) StashClear(context.Context) error {
	r.record("stash clear")
	return nil
}

func (r *fakeRepo) CreateTag(_ context.Context, name, _, _ string) error {
	r.record("create tag " + name)
	return nil
}

func (r *fakeRepo) DeleteTag(_ context.Context, name string) error {
	r.record("delete tag " + name)
	return nil
}

func (r *fakeRepo) DeleteBranch(_ context.Context, name string, force bool) error {
	r.record(fmt.Sprintf("delete %s force %t", name, force))
	if !force && r.unmerged {
		return errors.New("error: the branch '" + name + "' is not fully merged")
	}
	return nil
}

func (r *fakeRepo) DeleteRemoteRef(_ context.Context, remote, ref string) error {
	r.record("delete remote " + remote + " " + ref)
	return nil
}

func (r *fakeRepo) log() []string {
	r.mu.Lock()
	defer r.mu.Unlock()
	return slices.Clone(r.calls)
}

func newFakeGit(t *testing.T, r *fakeRepo) (*Git, *fakeHost) {
	t.Helper()
	if r.dir == "" {
		r.dir = tempDir(t)
	}
	return newFakeGitOn(t, r, newFakeHost(r.dir))
}

func newFakeGitOn(t *testing.T, r *fakeRepo, h *fakeHost) (*Git, *fakeHost) {
	t.Helper()
	d := deps{
		available: func() bool { return true },
		open:      func(context.Context, string, string) (repo, error) { return r, nil },
		initRepo:  func(_ context.Context, _, branch string) error { r.record("init " + branch); return nil },
		watch: func(ctx context.Context, _ string, _ func()) {
			if r.watching {
				<-ctx.Done()
			}
		},
		ask:    func(_ *mygo.Window, q question) int { return h.choose(q) },
		trash:  func(path string) error { return r.trashed(path) },
		reveal: func(path string) { h.revealed = append(h.revealed, path) },
	}
	g := newGit(h, d)
	t.Cleanup(g.Close)
	h.drain(t, func() bool { return g.ready() && g.status() != nil })
	return g, h
}

func (r *fakeRepo) Show(_ context.Context, rev, path string) ([]byte, error) {
	text, ok := r.shows[rev+":"+path]
	if !ok {
		return nil, git.ErrNotFound
	}
	return []byte(text), nil
}

func (r *fakeRepo) MergeVersions(context.Context, string) ([]byte, []byte, []byte, error) {
	return []byte(r.versions[0]), []byte(r.versions[1]), []byte(r.versions[2]), nil
}

func (r *fakeRepo) Conflicts(context.Context) ([]git.ConflictFile, error) { return r.conflict, nil }

func (r *fakeRepo) MarkResolved(_ context.Context, paths ...string) error {
	r.record("resolved " + strings.Join(paths, ","))
	return nil
}

func (r *fakeRepo) Blame(context.Context, string, string, []byte) ([]git.BlameLine, error) {
	return r.blame, nil
}

func (r *fakeRepo) Apply(_ context.Context, patch []byte, cached, reverse bool) error {
	r.mu.Lock()
	r.patches = append(r.patches, string(patch))
	r.mu.Unlock()
	r.record(fmt.Sprintf("apply cached %t reverse %t", cached, reverse))
	return nil
}

func (r *fakeRepo) lastPatch() string {
	r.mu.Lock()
	defer r.mu.Unlock()
	if len(r.patches) == 0 {
		return ""
	}
	return r.patches[len(r.patches)-1]
}

func (r *fakeRepo) OutgoingCommits(context.Context) ([]git.Commit, error) { return r.commits, nil }

func (r *fakeRepo) IncomingCommits(context.Context) ([]git.Commit, error) {
	return nil, git.ErrNoUpstream
}

func (r *fakeRepo) FetchAll(_ context.Context, prune bool, _ func(string)) error {
	r.record(fmt.Sprintf("fetch all prune %t", prune))
	return nil
}

func (r *fakeRepo) Fetch(_ context.Context, remote string, prune bool, _ func(string)) error {
	r.record(fmt.Sprintf("fetch %s prune %t", remote, prune))
	return nil
}

func (r *fakeRepo) FetchTags(_ context.Context, remote string, tags []string) error {
	r.record("fetch tags " + remote + " " + strings.Join(tags, ","))
	return nil
}

func (r *fakeRepo) LooksRebased(context.Context, string) bool { return r.rebased }

func (r *fakeRepo) Pull(_ context.Context, o git.PullOptions) (git.OpResult, error) {
	r.mu.Lock()
	r.pulled = o
	r.mu.Unlock()
	r.record("pull")
	return git.OpResult{}, r.pullErr
}

func (r *fakeRepo) Push(_ context.Context, o git.PushOptions) error {
	r.mu.Lock()
	r.pushed = o
	r.mu.Unlock()
	r.record("push")
	if o.Remote != "" {
		return nil
	}
	return r.pushErr
}
