package gitui

import (
	"bytes"
	"image"
	"image/png"
	"os"
	"path/filepath"
	"testing"

	"github.com/ZerGo0/editor/internal/git"
	"github.com/ZerGo0/editor/internal/git/diffmode"
)

const imagePath = "logo.png"

func writeTestPNG(t *testing.T, path string, w, h int) {
	t.Helper()
	var buf bytes.Buffer
	if err := png.Encode(&buf, image.NewNRGBA(image.Rect(0, 0, w, h))); err != nil {
		t.Fatal(err)
	}
	if err := os.WriteFile(path, buf.Bytes(), 0o600); err != nil {
		t.Fatal(err)
	}
}

func TestImageDiffShowsTheComparison(t *testing.T) {
	if !git.Available() {
		t.Skip("git is not installed")
	}
	dir := newTempRepo(t)
	writeTestPNG(t, filepath.Join(dir, imagePath), 4, 3)
	commitAll(t, dir, "init")
	writeTestPNG(t, filepath.Join(dir, imagePath), 8, 6)
	useSession(t, diffmode.Options{})
	g, h := newRealGit(t, dir)
	g.openDiff(diffWorkTree, imagePath)
	tab := g.tabs[diffSource{kind: diffWorkTree, path: imagePath}.id()]
	h.drain(t, func() bool { return tab.media != nil || tab.err.Peek() != nil })
	if tab.err.Peek() != nil || tab.state != nil {
		t.Fatalf("err %v, text diff %v", tab.err.Peek(), tab.state != nil)
	}
	tt := newTester(g, tab.view)
	tt.Frame()
	if _, ok := tt.Find("File comparison"); !ok {
		t.Errorf("no file comparison: %q", tt.Texts())
	}
}
