package gitui

import (
	"context"
	"path/filepath"
	"testing"

	"github.com/ZerGo0/editor/internal/git"
	"github.com/ZerGo0/editor/internal/git/diffmode"
	"github.com/ZerGo0/editor/internal/testutil"
	"github.com/egoist/mygo"
)

const (
	tabbedCode  = "func a() int {\n\tx := 1\n\ty := 2\n\treturn x + y\n}\n"
	spacedCode  = "func a() int {\n    x := 1\n    y := 2\n    return x + y\n}\n"
	editedCode  = "func a() int {\n    x := 1\n    y := 3\n    return x + y\n}\n"
	codePath    = "main.go"
	sessionNone = git.WhitespaceNone
)

func useSession(t *testing.T, o diffmode.Options) {
	t.Helper()
	saved := diffmode.Session.Get()
	t.Cleanup(func() { diffmode.Session.Set(saved) })
	diffmode.Session.Set(o)
}

func newRealGit(t *testing.T, dir string) (*Git, *fakeHost) {
	t.Helper()
	r := openTemp(t, dir)
	h := newFakeHost(dir)
	g := newGit(h, deps{
		available: func() bool { return true },
		open:      func(context.Context, string, string) (repo, error) { return r, nil },
		initRepo:  func(context.Context, string, string) error { return nil },
		watch:     func(context.Context, string, func()) {},
		ask:       func(*mygo.Window, question) int { return 0 },
	})
	t.Cleanup(g.Close)
	h.drain(t, func() bool { return g.ready() && g.status() != nil })
	return g, h
}

func TestIgnoreWhitespacesHidesIndentationChange(t *testing.T) {
	if !git.Available() {
		t.Skip("git is not installed")
	}
	dir := newTempRepo(t)
	testutil.WriteFile(t, filepath.Join(dir, codePath), tabbedCode)
	commitAll(t, dir, "init")
	testutil.WriteFile(t, filepath.Join(dir, codePath), editedCode)
	useSession(t, diffmode.Options{Whitespace: git.WhitespaceIgnore})
	g, h := newRealGit(t, dir)
	g.openDiff(diffWorkTree, codePath)
	tab := g.tabs[diffSource{kind: diffWorkTree, path: codePath}.id()]
	h.drain(t, func() bool { return tab.engine != nil && tab.engine.Filtered() })
	if added, deleted := tab.state.Stats(); added != 1 || deleted != 1 {
		t.Fatalf("ignored stats = +%d -%d", added, deleted)
	}
	if tab.state.New.String() != editedCode {
		t.Fatalf("new text = %q", tab.state.New.String())
	}
	tt := newTester(g, tab.view)
	for _, want := range []string{"Ignore whitespaces", "Show Moved Code", "Read only"} {
		if !tt.HasText(want) {
			t.Fatalf("missing %q in %v", want, tt.Texts())
		}
	}
	diffmode.Session.Whitespace.Set(sessionNone)
	tt.Frame()
	if added, _ := tab.state.Stats(); added < 3 {
		t.Fatalf("plain stats = +%d", added)
	}
	if tab.engine.Filtered() {
		t.Fatal("still filtered in plain mode")
	}
}

func TestIgnoreWhitespacesOnlyIndentation(t *testing.T) {
	if !git.Available() {
		t.Skip("git is not installed")
	}
	dir := newTempRepo(t)
	testutil.WriteFile(t, filepath.Join(dir, codePath), tabbedCode)
	commitAll(t, dir, "init")
	testutil.WriteFile(t, filepath.Join(dir, codePath), spacedCode)
	useSession(t, diffmode.Options{Whitespace: git.WhitespaceIgnore})
	g, h := newRealGit(t, dir)
	g.openDiff(diffWorkTree, codePath)
	tab := g.tabs[diffSource{kind: diffWorkTree, path: codePath}.id()]
	h.drain(t, func() bool { return tab.engine != nil && tab.engine.Filtered() })
	if hunks := tab.state.Hunks(); len(hunks) != 0 {
		t.Fatalf("hunks = %+v", hunks)
	}
	diffmode.Session.Whitespace.Set(sessionNone)
	newTester(g, tab.view).Frame()
	if hunks := tab.state.Hunks(); len(hunks) == 0 {
		t.Fatal("the indentation change is hidden in plain mode")
	}
}

func TestPatchTabFiltersWhitespace(t *testing.T) {
	if !git.Available() {
		t.Skip("git is not installed")
	}
	dir := newTempRepo(t)
	testutil.WriteFile(t, filepath.Join(dir, codePath), tabbedCode)
	commitAll(t, dir, "init")
	testutil.WriteFile(t, filepath.Join(dir, codePath), spacedCode)
	useSession(t, diffmode.Options{})
	g, h := newRealGit(t, dir)
	g.openPatchTab("test-patch", "Patch", func(ctx context.Context, r repo) ([]patchItem, error) {
		fds, err := r.DiffWorkTree(ctx)
		return fileDiffItems(fds), err
	})
	tab := g.patchTabs["test-patch"]
	h.drain(t, func() bool { return !tab.loading.Peek() && len(tab.items.Peek()) > 0 })
	tt := newTester(g, tab.render)
	if !tt.HasText("Ignore Whitespace") || tt.HasText("Only whitespace changed") {
		t.Fatalf("texts = %v", tt.Texts())
	}
	diffmode.Session.Whitespace.Set(git.WhitespaceIgnore)
	tt.Frame()
	if !tt.HasText("Only whitespace changed") {
		t.Fatalf("texts = %v", tt.Texts())
	}
}
