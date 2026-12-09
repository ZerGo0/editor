package workspace

import (
	"path/filepath"
	"testing"

	"github.com/ZerGo0/editor/internal/layout"
	"github.com/ZerGo0/editor/internal/session"
	"github.com/ZerGo0/editor/internal/testutil"
	"github.com/egoist/mygo/ui"
)

func typeInAnEditor(t *testing.T, w *Workspace, path string) {
	t.Helper()
	tt := ui.NewTester(w.View, testWideW, testViewH)
	frame := func() {
		w.runPendingUpdates()
		tt.Frame()
	}
	_, entry := openTab(t, w, path)
	frame()
	frame()
	if w.git != nil {
		waitGitBase(t, w, path, frame)
	}
	tt.ClickAt(ui.Point{X: editorX, Y: editorY})
	frame()
	for _, r := range "xyz" {
		tt.Type(string(r))
		frame()
		frame()
	}
	if !entry.doc.Modified() {
		t.Fatal("typing did not edit the file")
	}
	testutil.MustBeQuiet(t, tt)
}

func TestTypingInAnEditorWritesNoSignalInABody(t *testing.T) {
	t.Parallel()
	ui.TakeTurn(t)
	w, root := stateWorkspace(t, session.Project{})
	typeInAnEditor(t, w, filepath.Join(root, "a.go"))
}

func TestTypingInAnEditorOfARepositoryWritesNoSignalInABody(t *testing.T) {
	t.Parallel()
	ui.TakeTurn(t)
	root := newCommittedRepo(t, map[string]string{trackedFile: trackedSource})
	w := newTestWorkspace(t, root, newTestEnv(t), session.Project{})
	w.attachGit()
	typeInAnEditor(t, w, filepath.Join(root, trackedFile))
}

func TestTypingInASplitOfTheSameFileWritesNoSignalInABody(t *testing.T) {
	t.Parallel()
	ui.TakeTurn(t)
	w, root := stateWorkspace(t, session.Project{})
	_, entry := openTab(t, w, filepath.Join(root, "a.go"))
	tt := ui.NewTester(w.View, testWideW, testViewH)
	tt.Frame()
	tt.Frame()
	w.SplitEditor(layout.Right)
	tt.Frame()
	tt.Frame()
	tt.ClickAt(ui.Point{X: editorX, Y: editorY})
	tt.Frame()
	for _, r := range "xyz" {
		tt.Type(string(r))
		tt.Frame()
		tt.Frame()
	}
	tt.Key(0, ui.KeyEnter)
	tt.Frame()
	tt.Key(0, ui.KeyBackspace)
	tt.Frame()
	if !entry.doc.Modified() {
		t.Fatal("typing did not edit the file")
	}
	testutil.MustBeQuiet(t, tt)
}
