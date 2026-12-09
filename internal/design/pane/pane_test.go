package pane

import (
	"testing"

	"github.com/ZerGo0/editor/internal/design/token"
	s "github.com/egoist/mygo/style"
	"github.com/egoist/mygo/ui"
)

const (
	testWidth  = 300
	testHeight = 200
)

func TestHeaderTogglesWithKeyboard(t *testing.T) {
	open := ui.NewSignal(true)
	tt := ui.NewTester(func() {
		Section("Outline", open, SectionOptions{}, func() { ui.Text("body") })
	}, testWidth, testHeight)
	info, ok := tt.AccessNamed("Outline")
	if !ok || !info.Expanded {
		t.Fatalf("header = %+v, want an expanded control", info)
	}
	tt.Key(0, ui.KeyTab)
	tt.Key(0, ui.KeySpace)
	if open.Peek() {
		t.Fatal("Space does not collapse the section")
	}
	if _, ok := tt.Find("body"); ok {
		t.Fatal("collapsed section still shows its body")
	}
	if info, _ := tt.AccessNamed("Outline"); info.Expanded {
		t.Fatal("collapsed header still reports expanded")
	}
	if u := tt.Untracked(); len(u) != 0 {
		t.Fatalf("untracked reads: %v", u)
	}
}

func TestToolbarRole(t *testing.T) {
	tt := ui.NewTester(func() {
		Toolbar("Explorer Actions", func() { ui.Button("New File") })
	}, testWidth, testHeight)
	if _, ok := tt.AccessByRole(ui.RoleToolbar, "Explorer Actions"); !ok {
		t.Fatal("toolbar has no toolbar role")
	}
}

func stackPanes() []Pane {
	return []Pane{{ID: "a", Title: "Alpha"}, {ID: "b", Title: "Beta"}}
}

func TestStackSashResizesWithKeysAndResetsEvenly(t *testing.T) {
	st := NewStackState()
	tt := ui.NewTester(func() { Stack(&st, stackPanes()) }, testWidth, testHeight*2)
	tt.Frame()
	info, ok := tt.AccessByRole(ui.RoleSplitter, "Resize Alpha")
	if !ok {
		t.Fatal("the sash between the sections has no splitter label")
	}
	tt.ClickAt(info.Bounds.Center())
	tt.Key(0, ui.KeyDown)
	tt.Frame()
	if w := st.Weights.Peek(); w["a"] <= w["b"] {
		t.Fatalf("Down did not grow the upper section: %v", w)
	}
	tt.Key(0, ui.KeyEnter)
	tt.Frame()
	if w := st.Weights.Peek(); len(w) != 0 {
		t.Fatalf("reset kept weights %v, want even sections", w)
	}
	if u := tt.Untracked(); len(u) != 0 {
		t.Fatalf("untracked reads: %v", u)
	}
}

const (
	splitWidth   = 800
	splitHeight  = 300
	splitStart   = 260
	splitDragOut = 10
	splitDragIn  = 300
)

func splitBed(t *testing.T, size *ui.Signal[float32], hidden *ui.Signal[bool], o SplitOptions) (*ui.Tester, func() ui.Rect) {
	t.Helper()
	var st SplitState
	o.Label, o.Hidden, o.Snap, o.FirstMin = "Resize Side", hidden, SnapFirst, token.SidebarMinWidth
	tt := ui.NewTester(func() {
		Split(&st, size, o, func() { ui.Text("side") }, func() { ui.Text("main") }).Style(s.Width(s.Fill), s.Height(s.Fill))
	}, splitWidth, splitHeight)
	tt.Frame()
	tt.Frame()
	sash := func() ui.Rect {
		info, ok := tt.AccessByRole(ui.RoleSplitter, "Resize Side")
		if !ok {
			t.Fatal("no sash")
		}
		return info.Bounds
	}
	return tt, sash
}

func dragSash(tt *ui.Tester, r ui.Rect, toX float32) {
	y := r.Y + r.H/2
	tt.Press(ui.Point{X: r.X + r.W/2, Y: y}, 0)
	tt.MoveTo(ui.Point{X: toX, Y: y})
}

func TestSplitHidesTheSideDraggedPastHalfItsMinimumAndShowsItAgain(t *testing.T) {
	size, hidden := ui.NewSignal(float32(splitStart)), ui.NewSignal(false)
	tt, sash := splitBed(t, size, hidden, SplitOptions{})
	r := sash()
	dragSash(tt, r, splitDragOut)
	if !hidden.Peek() || tt.HasText("side") {
		t.Fatalf("dragged to x=%d: hidden=%v, want the side hidden", splitDragOut, hidden.Peek())
	}
	tt.MoveTo(ui.Point{X: splitDragIn, Y: r.Y + r.H/2})
	tt.Frame()
	tt.Release(ui.Point{X: splitDragIn, Y: r.Y + r.H/2})
	if hidden.Peek() || !tt.HasText("side") {
		t.Fatal("dragging back did not show the side again")
	}
	if v := size.Peek(); v < splitDragIn-token.SashSize.Px() || v > splitDragIn+token.SashSize.Px() {
		t.Fatalf("size = %v, want about %d", v, splitDragIn)
	}
}

func TestSplitStopsAtTheMinimumWithoutSnap(t *testing.T) {
	size := ui.NewSignal(float32(splitStart))
	var st SplitState
	tt := ui.NewTester(func() {
		Split(&st, size, SplitOptions{Label: "Resize Side", FirstMin: token.SidebarMinWidth, Reset: splitStart}, func() { ui.Text("side") }, func() { ui.Text("main") }).Style(s.Width(s.Fill), s.Height(s.Fill))
	}, splitWidth, splitHeight)
	tt.Frame()
	tt.Frame()
	info, _ := tt.AccessByRole(ui.RoleSplitter, "Resize Side")
	dragSash(tt, info.Bounds, splitDragOut)
	tt.Release(ui.Point{X: splitDragOut, Y: info.Bounds.Y})
	if v := size.Peek(); v != token.SidebarMinWidth.Px() {
		t.Fatalf("size = %v, want the minimum %v", v, token.SidebarMinWidth.Px())
	}
	if total := st.Total(); total != splitWidth {
		t.Fatalf("Total() = %v, want %d", total, splitWidth)
	}
	info, _ = tt.AccessByRole(ui.RoleSplitter, "Resize Side")
	tt.ClickAt(info.Bounds.Center())
	tt.Key(0, ui.KeyEnter)
	if v := size.Peek(); v != splitStart {
		t.Fatalf("reset size = %v, want %d", v, splitStart)
	}
}
