package gitui

import (
	"os"
	"path/filepath"
	"slices"
	"testing"

	"github.com/ZerGo0/editor/internal/git"
	"github.com/ZerGo0/editor/internal/multidiff"
	"github.com/egoist/mygo/ui"
)

func writeWorkFile(t *testing.T, dir, rel string) string {
	t.Helper()
	abs := filepath.Join(dir, rel)
	if err := os.WriteFile(abs, []byte("package a\n"), 0o644); err != nil {
		t.Fatal(err)
	}
	return abs
}

func TestBranchFromPicksARefThenNamesAndChecksOut(t *testing.T) {
	r := &fakeRepo{status: &git.Status{Branch: "main", OID: "a"}, branches: []git.Branch{{Name: "main", Current: true}, {Name: "feature"}}}
	g, h := newFakeGit(t, r)
	h.answer = "topic name"
	if !g.Run("git.branchFrom") || !g.branches.open || g.branches.spec.pick == nil {
		t.Fatal("git.branchFrom did not open the ref picker")
	}
	tt := newTester(g, func(*ui.Context) {})
	h.drain(t, func() bool { tt.Frame(); return tt.HasText("feature") })
	if !tt.HasText("HEAD") {
		t.Errorf("the picker has no HEAD row: %v", tt.Texts())
	}
	if err := tt.Click("feature"); err != nil {
		t.Fatal(err)
	}
	tt.Frame()
	if g.branches.open {
		t.Error("the picker stayed open after a ref was chosen")
	}
	h.drain(t, func() bool { return r.called("branch topic-name from feature checkout true") })
	if len(h.asked) != 1 || h.asked[0] != branchNamePrompt {
		t.Errorf("prompts = %v", h.asked)
	}
}

func TestExistingBranchNameIsRejectedWithTheVSCodeText(t *testing.T) {
	r := &fakeRepo{status: &git.Status{Branch: "main", OID: "a"}, branches: []git.Branch{{Name: "main", Current: true}}}
	g, h := newFakeGit(t, r)
	var asked func(string) error
	h.onAsk = func(submit func(string) error) { asked = submit }
	g.Run("git.branch")
	if asked == nil {
		t.Fatal("git.branch did not ask for a name")
	}
	if err := asked("main"); err == nil || err.Error() != `Branch "main" already exists` {
		t.Fatalf("error = %v", err)
	}
	if err := asked("a b"); err != nil {
		t.Fatal(err)
	}
	h.drain(t, func() bool { return r.called("branch a-b from HEAD checkout true") })
}

func TestCheckoutAndBranchFromAreActions(t *testing.T) {
	titles := map[string]string{}
	for _, a := range Actions {
		titles[a.ID] = a.Title
		if a.ID == "git.openFile2" && (a.Title != "Open File" || a.Category != "Git") {
			t.Errorf("git.openFile2 = %+v", a)
		}
	}
	want := map[string]string{
		"git.checkout": "Checkout to...", "git.checkoutDetached": "Checkout to (Detached)...", "git.branch": "Create Branch...",
		"git.branchFrom": "Create Branch From...", "git.renameBranch": "Rename Branch...", "git.deleteBranch": "Delete Branch...",
		"git.deleteRemoteBranch": "Delete Remote Branch...", "git.merge": "Merge...", "git.rebase": "Rebase Branch...",
		"git.createTag": "Create Tag...", "git.deleteTag": "Delete Tag...", "git.deleteRemoteTag": "Delete Remote Tag...",
		"git.addRemote": "Add Remote...", "git.removeRemote": "Remove Remote", "git.stash": "Stash",
		"git.stashIncludeUntracked": "Stash (Include Untracked)", "git.stashStaged": "Stash Staged", "git.stashPop": "Pop Stash...",
		"git.stashPopLatest": "Pop Latest Stash", "git.stashApply": "Apply Stash...", "git.stashApplyLatest": "Apply Latest Stash",
		"git.stashDrop": "Drop Stash...", "git.stashDropAll": "Drop All Stashes...", "git.stashView": "View Stash...",
		"git.createWorktree": "Create Worktree...", "git.deleteWorktree": "Delete Worktree...", "git.mergeAbort": "Abort Merge",
		"git.cherryPick": "Cherry Pick...", "git.cherryPickAbort": "Abort Cherry Pick", "git.cloneRecursive": "Clone (Recursive)",
		"git.openWorktree": "Open Worktree in Current Window", "git.openWorktreeInNewWindow": "Open Worktree in New Window",
		"git.openFile2": "Open File",
	}
	table := (&Git{}).actionTable()
	for id, title := range want {
		if titles[id] != title {
			t.Errorf("%s = %q, want %q", id, titles[id], title)
		}
		if _, ok := table[id]; !ok {
			t.Errorf("%s has no handler", id)
		}
	}
}

func TestOpenFileFromASingleFileDiff(t *testing.T) {
	r := &fakeRepo{status: testStatus()}
	g, h := newFakeGit(t, r)
	abs := writeWorkFile(t, r.dir, "work.go")
	src := diffSource{kind: diffWorkTree, path: "work.go"}
	g.diffTabFor(src)
	h.viewID = src.id()
	if !g.Run("git.openFile2") || !slices.Equal(h.opened, []string{abs}) {
		t.Fatalf("opened %v, want %s", h.opened, abs)
	}
}

func TestOpenFileFromTheStackedDiff(t *testing.T) {
	r := &fakeRepo{status: testStatus()}
	g, h := newFakeGit(t, r)
	abs := writeWorkFile(t, r.dir, "both.go")
	view := multidiff.New()
	view.SetEntries([]multidiff.Entry{{Key: "both.go", Path: "both.go"}, {Key: "work.go", Path: "work.go"}})
	g.patchTabs["git-changes:changes"] = &patchTab{g: g, id: "git-changes:changes", view: view}
	h.viewID = "git-changes:changes"
	g.Run("git.openFile2")
	if !slices.Equal(h.opened, []string{abs}) {
		t.Fatalf("opened %v, want the current file %s", h.opened, abs)
	}
}

func selectFileRow(t *testing.T, g *Git, rel string) {
	t.Helper()
	for i, e := range g.changes.current(g.snap.status) {
		if e.kind == entryFile && e.rows[0].file.Path == rel {
			g.changes.cursor = i
			return
		}
	}
	t.Fatalf("no row for %s", rel)
}

func TestOpenFileFromTheSelectedSCMRow(t *testing.T) {
	r := &fakeRepo{status: testStatus()}
	g, h := newFakeGit(t, r)
	abs := writeWorkFile(t, r.dir, "work.go")
	selectFileRow(t, g, "work.go")
	g.Run("git.openFile2")
	if len(h.opened) != 0 || h.notes[len(h.notes)-1] != noFileToOpen {
		t.Fatalf("opened %v, notes %v, want a note when the changes list has no focus", h.opened, h.notes)
	}
	h.scmOn = true
	g.Run("git.openFile2")
	if !slices.Equal(h.opened, []string{abs}) {
		t.Fatalf("opened %v, want %s", h.opened, abs)
	}
}

func TestOpenFileSkipsMissingFilesAndGroups(t *testing.T) {
	r := &fakeRepo{status: testStatus()}
	g, h := newFakeGit(t, r)
	h.scmOn = true
	selectFileRow(t, g, "staged.go")
	g.Run("git.openFile2")
	g.changes.cursor = 0
	g.Run("git.openFile2")
	if len(h.opened) != 0 || len(h.notes) != 2 || h.notes[1] != noFileToOpen {
		t.Fatalf("opened %v, notes %v, want two notes", h.opened, h.notes)
	}
}
