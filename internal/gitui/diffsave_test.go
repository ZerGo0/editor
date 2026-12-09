package gitui

import (
	"path/filepath"
	"testing"

	"github.com/ZerGo0/editor/internal/git"
	"github.com/ZerGo0/editor/internal/testutil"
)

func TestWorkingTreeDiffEditsTheFileItShows(t *testing.T) {
	if !git.Available() {
		t.Skip("git is not installed")
	}
	dir := newTempRepo(t)
	testutil.WriteFile(t, filepath.Join(dir, codePath), tabbedCode)
	commitAll(t, dir, "init")
	testutil.WriteFile(t, filepath.Join(dir, codePath), editedCode)
	g, h := newRealGit(t, dir)
	for kind, want := range map[diffKind]string{diffWorkTree: filepath.Join(dir, codePath), diffStaged: ""} {
		g.openDiff(kind, codePath)
		if got := h.edits[diffSource{kind: kind, path: codePath}.id()]; got != want {
			t.Errorf("diff kind %v edits %q, want %q", kind, got, want)
		}
	}
}
