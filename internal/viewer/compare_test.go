package viewer

import (
	"errors"
	"os"
	"testing"

	"github.com/egoist/mygo/ui"
)

func TestCompareKind(t *testing.T) {
	t.Parallel()
	cases := []struct {
		name, path, old, new string
		want                 Kind
	}{
		{"text", "a.go", "package a\n", "package b\n", None},
		{"image by extension", "logo.png", "", "not decoded", Image},
		{"image by content", "logo", "", "\x89PNG\r\n\x1a\nrest", Image},
		{"svg stays text", "icon.svg", "<svg/>", "<svg></svg>", None},
		{"video", "clip.mp4", "", "data", Video},
		{"audio", "song.mp3", "data", "", Audio},
		{"pdf", "doc.pdf", "", "%PDF-1.4", PDF},
		{"binary", "data.bin", "a\x00b", "", Hex},
	}
	for _, tc := range cases {
		if got := CompareKind(tc.path, tc.old, tc.new); got != tc.want {
			t.Errorf("%s: kind = %s, want %s", tc.name, got, tc.want)
		}
	}
}

func TestOpenCompareNotices(t *testing.T) {
	t.Parallel()
	h := newFakeHost()
	cases := []struct {
		name, path, data string
		want             error
	}{
		{"binary", "data.bin", "a\x00b", ErrBinary},
		{"lfs pointer", "logo.png", lfsPointerPrefix + "\noid sha256:abc\nsize 12\n", ErrLFSPointer},
		{"text", "a.txt", "text", nil},
	}
	for _, tc := range cases {
		if cmp, err := OpenCompare(h, tc.path, "", tc.data); cmp != nil || !errors.Is(err, tc.want) {
			t.Errorf("%s: %v %v, want %v", tc.name, cmp, err, tc.want)
		}
	}
}

func readPNG(t *testing.T, w, h int) string {
	t.Helper()
	data, err := os.ReadFile(writePNG(t, t.TempDir(), "a.png", w, h))
	if err != nil {
		t.Fatal(err)
	}
	return string(data)
}

func compareTester(t *testing.T, oldData, newData string) (*Compare, *fakeHost, *ui.Tester) {
	t.Helper()
	h := newFakeHost()
	cmp, err := OpenCompare(h, "logo.png", oldData, newData)
	if err != nil || cmp == nil {
		t.Fatalf("open: %v %v", cmp, err)
	}
	t.Cleanup(cmp.Close)
	tt := ui.NewTester(func() { cmp.View() }, testWidth, testHeight)
	return cmp, h, tt
}

func sidesDecoded(cmp *Compare, sides int) bool {
	if !cmp.ready.Peek() || len(cmp.sides) != sides {
		return false
	}
	for _, s := range cmp.sides {
		if s.state.pane.(*imagePane).pic.Peek() == nil {
			return false
		}
	}
	return true
}

func TestCompareShowsBothVersions(t *testing.T) {
	cmp, h, tt := compareTester(t, readPNG(t, 4, 3), readPNG(t, 8, 6))
	settle(t, h, tt, func() bool { return sidesDecoded(cmp, 2) })
	for _, want := range []string{originalLabel, modifiedLabel, "4 x 3 px", "8 x 6 px"} {
		if !tt.HasText(want) {
			t.Errorf("missing %q in %q", want, tt.Texts())
		}
	}
	if _, ok := tt.Find(compareLabel); !ok {
		t.Error("the comparison has no accessible label")
	}
	if name := cmp.sides[1].state.name(); name != "logo.png" {
		t.Errorf("file name = %q", name)
	}
}

func TestCompareShowsOnlyTheAddedVersion(t *testing.T) {
	cmp, h, tt := compareTester(t, "", readPNG(t, 4, 3))
	settle(t, h, tt, func() bool { return sidesDecoded(cmp, 1) })
	if cmp.sides[0].label != modifiedLabel || tt.HasText(originalLabel) {
		t.Errorf("sides: %q", tt.Texts())
	}
}

func TestCompareRemovesItsFilesOnClose(t *testing.T) {
	cmp, h, tt := compareTester(t, "", readPNG(t, 4, 3))
	settle(t, h, tt, func() bool { return cmp.ready.Peek() })
	cmp.mu.Lock()
	dir := cmp.dir
	cmp.mu.Unlock()
	if _, err := os.Stat(dir); err != nil {
		t.Fatalf("no temporary files: %v", err)
	}
	cmp.Close()
	if _, err := os.Stat(dir); !errors.Is(err, os.ErrNotExist) {
		t.Errorf("the temporary files were not removed: %v", err)
	}
}
