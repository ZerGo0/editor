package workspace

import (
	"path/filepath"
	"testing"

	"github.com/ZerGo0/editor/internal/backup"
	"github.com/egoist/mygo/ui"
)

func TestOpenEditorsRowShowsTheDotOfARestoredBackup(t *testing.T) {
	t.Parallel()
	ui.TakeTurn(t)
	b := newMouseBed(t, map[string]string{"a.txt": "a\n"})
	b.w.setCollapsed(&b.w.explorerPanes, openEditorsPane, false)
	path := filepath.Join(b.root, "a.txt")
	e := &docEntry{loading: true}
	b.w.docs[path] = e
	b.open("a.txt")
	doc, kind, stamp, err := loadFile(path, false)
	if err != nil {
		t.Fatal(err)
	}
	b.w.finishLoad(e, path, loaded{doc: doc, kind: kind, stamp: stamp, backup: "restored\n"}, backup.Meta{}, true)
	b.tt.Frame()
	b.tt.Frame()
	if !doc.Modified() {
		t.Fatal("the backup did not mark the document as modified")
	}
	if _, ok := b.tt.AccessNamed(unsavedLabel); !ok {
		t.Fatal("no unsaved dot in the Open Editors row")
	}
}
