package workspace

import (
	"path/filepath"
	"testing"

	"github.com/ZerGo0/editor/internal/session"
	"github.com/ZerGo0/editor/internal/testutil"
	"github.com/egoist/mygo/ui"
)

func TestRenamingAnOpenFileRelabelsBreadcrumbAndEditor(t *testing.T) {
	t.Parallel()
	ui.TakeTurn(t)
	root := t.TempDir()
	testutil.WriteFiles(t, root, map[string]string{"old.txt": "x\n", "dir/in.txt": "y\n"})
	w := newTestWorkspace(t, root, newTestEnv(t), session.Project{})
	tt := ui.NewTester(w.View, 1200, 800)
	openTab(t, w, filepath.Join(root, "dir", "in.txt"))
	openTab(t, w, filepath.Join(root, "old.txt"))
	tt.Frame()
	tt.Frame()
	if _, ok := tt.AccessNamed("old.txt"); !ok {
		t.Fatal("no old.txt label before the rename")
	}
	if err := w.renameEntry(filepath.Join(root, "old.txt"), "new.txt"); err != nil {
		t.Fatal(err)
	}
	tt.Frame()
	tt.Frame()
	for _, a := range tt.AccessAll() {
		if a.Name == "old.txt" {
			t.Fatalf("stale label %q (role %v) after the rename", a.Name, a.Role)
		}
	}
	if err := w.renameEntry(filepath.Join(root, "dir"), "dir2"); err != nil {
		t.Fatal(err)
	}
	tt.Frame()
	tt.Frame()
	for _, a := range tt.AccessAll() {
		if a.Name == "dir" {
			t.Fatalf("stale folder label %q after the folder rename", a.Name)
		}
	}
}
