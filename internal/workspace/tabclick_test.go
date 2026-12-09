package workspace

import (
	"strings"
	"testing"

	"github.com/ZerGo0/editor/internal/layout"
	"github.com/egoist/mygo/ui"
)

func (b *mouseBed) pressTab(name string, nth int) {
	var matches []ui.Rect
	for _, a := range b.tt.AccessAll() {
		if a.Role == ui.RoleTab && strings.HasPrefix(a.Name, name) {
			matches = append(matches, a.Bounds)
		}
	}
	r := matches[nth]
	x, y := center(r)
	p := ui.Point{X: x, Y: y}
	b.tt.MoveTo(p)
	b.tt.Press(p, 0)
	b.tt.Frame()
	b.tt.Release(p)
	b.tt.Frame()
	b.tt.Frame()
}

func TestClickingATabKeepsTypingInTheEditor(t *testing.T) {
	b := newMouseBed(t, map[string]string{"a.txt": "a\n", "b.txt": "b\n"})
	b.open("a.txt", "b.txt")
	for _, typed := range []string{"x", "y"} {
		b.pressTab("a.txt", 0)
		b.tt.Type(typed)
	}
	if got := b.w.active.ActiveTab().Editor.Buffer.String(); got != "xya\n" {
		t.Fatalf("buffer %q, want %q", got, "xya\n")
	}
}

func TestClickingTheActiveTabOfAnotherGroupMakesItActive(t *testing.T) {
	b := newFilesBed(t)
	b.open("a.txt")
	b.w.SplitEditor(layout.Right)
	b.settle()
	first := b.w.layout.Groups()[0]
	if b.w.active == first {
		t.Fatal("the split group must be active")
	}
	b.pressTab("a.txt", 0)
	if b.w.active != first {
		t.Fatal("the clicked group must become active")
	}
}
