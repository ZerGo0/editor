package workspace

import (
	"testing"

	"github.com/egoist/mygo/ui"
)

func openEditorsBed(t *testing.T) *mouseBed {
	t.Helper()
	b := newMouseBed(t, map[string]string{"a.txt": "a\n", "b.txt": "b\n", "c.txt": "c\n"})
	b.w.setCollapsed(&b.w.explorerPanes, openEditorsPane, false)
	b.open("a.txt", "b.txt", "c.txt")
	return b
}

func TestOpenEditorsMiddleClickCloses(t *testing.T) {
	t.Parallel()
	ui.TakeTurn(t)
	b := openEditorsBed(t)
	x, y := center(b.bounds(ui.RoleListItem, "b.txt"))
	if x == 0 && y == 0 {
		t.Fatal("no Open Editors row for b.txt")
	}
	b.tt.PressButton(ui.Point{X: x, Y: y}, mouseButtonMid, 1)
	b.tt.Frame()
	b.tt.ReleaseButton(ui.Point{X: x, Y: y}, mouseButtonMid)
	b.tt.Frame()
	if got := b.tabs(); got != "a.txt,*c.txt" {
		t.Fatalf("after the middle click: %s", got)
	}
}

func TestOpenEditorsKeys(t *testing.T) {
	t.Parallel()
	ui.TakeTurn(t)
	b := openEditorsBed(t)
	b.tt.Frame()
	if got, want := b.w.tools.openSel.Peek(), b.w.active.ActiveTab().ID; got != want {
		t.Fatalf("the Open Editors row is %v; want the active editor", got)
	}
	if err := b.tt.Focus("c.txt"); err != nil {
		t.Fatal(err)
	}
	b.tt.Frame()
	b.tt.Key(0, ui.KeyUp)
	b.tt.Frame()
	b.tt.Key(0, ui.KeyBackspace)
	b.tt.Frame()
	if got := b.tabs(); got != "a.txt,*c.txt" {
		t.Fatalf("after Backspace on b.txt: %s", got)
	}
	b.tt.Key(0, ui.KeyHome)
	b.tt.Key(0, ui.KeyEnter)
	b.tt.Frame()
	if got := b.tabs(); got != "*a.txt,c.txt" {
		t.Fatalf("after Enter on a.txt: %s", got)
	}
}
