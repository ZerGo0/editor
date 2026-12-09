package workspace

import (
	"path/filepath"
	"testing"

	"github.com/ZerGo0/editor/internal/testutil"
)

func TestSaveInAFileCompareSavesTheEditedFile(t *testing.T) {
	b := newMouseBed(t, map[string]string{"a.txt": "a\n", "b.txt": "b\n"})
	left, right := filepath.Join(b.root, "a.txt"), filepath.Join(b.root, "b.txt")
	b.w.compareWith(left, right)
	b.settle()
	if !isVirtual(b.w.active.ActiveTab().Path) {
		t.Fatalf("the compare tab is not active: %s", b.tabs())
	}
	d := b.w.doc(right)
	d.Buffer.Set("edited\n")
	b.w.Save()
	if d.Modified() || testutil.ReadText(t, right) != "edited\n" {
		t.Fatalf("modified %v, file %q", d.Modified(), testutil.ReadText(t, right))
	}
}

func TestSaveInAViewThatEditsAFileSavesThatFile(t *testing.T) {
	b := newMouseBed(t, map[string]string{"a.txt": "a\n"})
	path := filepath.Join(b.root, "a.txt")
	b.w.OpenFile(path, false, true)
	b.w.OpenViewWith("diff:a.txt", "a.txt (Working Tree)", func() {}, false, true, path)
	b.settle()
	if !isVirtual(b.w.active.ActiveTab().Path) {
		t.Fatalf("the view tab is not active: %s", b.tabs())
	}
	b.w.Buffer(path).Set("edited\n")
	b.w.Save()
	if d := b.w.doc(path); d.Modified() || testutil.ReadText(t, path) != "edited\n" {
		t.Fatalf("modified %v, file %q", d.Modified(), testutil.ReadText(t, path))
	}
}
