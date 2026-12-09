package files

import (
	"context"
	"os"
	"path/filepath"
	"testing"

	"github.com/ZerGo0/editor/internal/testutil"
)

func TestSameEntriesReportsOnlyContentChanges(t *testing.T) {
	t.Parallel()
	never := func(string) bool { return false }
	tests := []struct {
		name   string
		change func(t *testing.T, root string)
		dirs   []string
		skip   func(rel string) bool
		want   bool
	}{
		{"content change", func(t *testing.T, root string) {
			testutil.WriteFile(t, filepath.Join(root, "src", "a.go"), "package b\n")
		}, []string{"src"}, never, true},
		{"new file", func(t *testing.T, root string) { testutil.WriteFile(t, filepath.Join(root, "src", "c.go"), "") }, []string{"src"}, never, false},
		{"removed file", func(t *testing.T, root string) { remove(t, filepath.Join(root, "src", "a.go")) }, []string{"src"}, never, false},
		{"new folder", func(t *testing.T, root string) { mkdir(t, filepath.Join(root, "src", "empty")) }, []string{"src"}, never, false},
		{"renamed folder", func(t *testing.T, root string) {
			rename(t, filepath.Join(root, "src", "sub"), filepath.Join(root, "src", "moved"))
		}, []string{"src"}, never, false},
		{"removed folder", func(t *testing.T, root string) {
			remove(t, filepath.Join(root, "src", "sub", "b.go"))
			remove(t, filepath.Join(root, "src", "sub"))
		}, []string{"src/sub"}, never, false},
		{"ignore file", func(t *testing.T, root string) {}, []string{"lib"}, never, false},
		{"skipped new file", func(t *testing.T, root string) { testutil.WriteFile(t, filepath.Join(root, "src", "a.log"), "") }, []string{"src"}, func(rel string) bool { return filepath.Ext(rel) == ".log" }, true},
		{"root", func(t *testing.T, root string) {}, []string{"."}, never, false},
	}
	for _, tt := range tests {
		t.Run(tt.name, func(t *testing.T) {
			t.Parallel()
			root := t.TempDir()
			testutil.WriteFiles(t, root, map[string]string{"src/a.go": "package a\n", "src/sub/b.go": "package sub\n", "lib/.gitignore": "*.log\n", "lib/x.go": ""})
			x := &Index{Root: root}
			if err := x.Refresh(context.Background(), never); err != nil {
				t.Fatal(err)
			}
			tt.change(t, root)
			if got := x.SameEntries(tt.dirs, tt.skip); got != tt.want {
				t.Fatalf("SameEntries = %v, want %v", got, tt.want)
			}
		})
	}
}

func TestSameEntriesNeedsAReadyIndex(t *testing.T) {
	t.Parallel()
	root := t.TempDir()
	testutil.WriteFiles(t, root, map[string]string{"src/a.go": ""})
	if (&Index{Root: root}).SameEntries([]string{"src"}, func(string) bool { return false }) {
		t.Fatal("an index that never loaded reports no change")
	}
}

func remove(t *testing.T, p string) {
	t.Helper()
	if err := os.Remove(p); err != nil {
		t.Fatal(err)
	}
}

func mkdir(t *testing.T, p string) {
	t.Helper()
	if err := os.Mkdir(p, 0o755); err != nil {
		t.Fatal(err)
	}
}

func rename(t *testing.T, from, to string) {
	t.Helper()
	if err := os.Rename(from, to); err != nil {
		t.Fatal(err)
	}
}
