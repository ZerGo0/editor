package quickinput

import (
	"math"
	"testing"

	"github.com/ZerGo0/editor/internal/design/action"
	"github.com/ZerGo0/editor/internal/design/chrome"
	"github.com/ZerGo0/editor/internal/design/token"
	s "github.com/egoist/mygo/style"
	"github.com/egoist/mygo/ui"
)

const (
	testWidth  = 800
	testHeight = 400
)

func static(items []Item) func() []Item {
	return func() []Item { return items }
}

func TestKeyboard(t *testing.T) {
	items := []Item{{Label: "a.go"}, {Label: "b.go"}, {Label: "c.go"}}
	accepted, alt, closed := none, false, false
	tt := ui.NewTester(func() {
		View("Go to File", NewState(), static(items), Options{
			OnAccept: func(i int, a bool) { accepted, alt = i, a },
			OnClose:  func() { closed = true },
		})
	}, testWidth, testHeight)
	if _, ok := tt.AccessByRole(ui.RoleDialog, "Go to File"); !ok {
		t.Fatal("quick input has no dialog role")
	}
	tt.Key(0, ui.KeyDown)
	tt.Key(0, ui.KeyEnter)
	if accepted != 1 || alt {
		t.Fatalf("accepted %d alt %v, want 1 without alt", accepted, alt)
	}
	tt.Key(ui.Super, ui.KeyEnter)
	if accepted != 1 || !alt {
		t.Fatalf("Cmd+Enter accepted %d alt %v, want 1 with alt", accepted, alt)
	}
	tt.Key(0, ui.KeyEscape)
	if !closed {
		t.Fatal("Escape does not close the quick input")
	}
	if u := tt.Untracked(); len(u) != 0 {
		t.Fatalf("untracked reads: %v", u)
	}
}

func TestRowReadsKeys(t *testing.T) {
	items := []Item{{Label: "Go to File...", Keys: "⌘P"}}
	tt := ui.NewTester(func() { View("Command Palette", NewState(), static(items), Options{}) }, testWidth, testHeight)
	for _, a := range tt.AccessAll() {
		if a.Name == "Go to File..." && a.Description == "⌘P" {
			return
		}
	}
	t.Fatal("no row reads its keys as its description")
}

func TestEmptyList(t *testing.T) {
	st := NewState()
	st.Selected.Set(4)
	tt := ui.NewTester(func() { View("Go to File", st, static(nil), Options{}) }, testWidth, testHeight)
	if _, ok := tt.Find(defaultEmpty); !ok {
		t.Fatal("empty quick input shows no message")
	}
	if got := st.Selected.Peek(); got != none {
		t.Fatalf("selected = %d on an empty list", got)
	}
}

const (
	centerCommand = "workbench.action.showCommands"
	panelLabel    = "Change Language Mode"
	sideWidth     = 140
)

func panelAndBar(t *testing.T, width int) (panel, bar ui.Rect) {
	t.Helper()
	action.SetCommands(nil)
	var center ui.Element
	tt := ui.NewTester(func() {
		ui.Column().Style(s.Width(s.Fill), s.Height(s.Fill)).Children(func() {
			ui.Row().Style(s.Width(s.Fill), s.Height(token.TitleBarHeight.Px()), s.Align(s.Center), s.Padding(0, token.PadRow.Px()), s.Gap(token.GapControl.Px())).Children(func() {
				ui.Box().Style(s.Width(sideWidth), s.NoShrink(true))
				center = chrome.CommandCenter("editor", centerCommand, nil)
				ui.Box().Style(s.Width(sideWidth), s.NoShrink(true))
			})
		})
		View(panelLabel, NewState(), static([]Item{{Label: "Go"}}), Options{})
	}, float32(width), testHeight)
	tt.Frame()
	tt.Frame()
	p, ok := tt.AccessByRole(ui.RoleDialog, panelLabel)
	if !ok {
		t.Fatal("no quick input panel")
	}
	return p.Bounds, center.Bounds()
}

func TestPanelMatchesTheCommandCenterBar(t *testing.T) {
	for _, width := range []int{1400, 1000, 901} {
		panel, bar := panelAndBar(t, width)
		if math.Abs(float64(panel.X-bar.X)) > 0.5 || math.Abs(float64(panel.W-bar.W)) > 1 {
			t.Errorf("%d: panel x %v width %v, bar x %v width %v; want the same edges", width, panel.X, panel.W, bar.X, bar.W)
		}
		if gap := panel.Y - (bar.Y + bar.H); gap != token.OffsetPopover.Px() {
			t.Errorf("%d: panel is %v px below the bar, want %v", width, gap, token.OffsetPopover.Px())
		}
		for _, v := range []float32{panel.X, panel.Y, panel.W} {
			if v != float32(math.Trunc(float64(v))) {
				t.Errorf("%d: panel %+v is not on whole pixels", width, panel)
				break
			}
		}
	}
}

func TestPanelUsesItsMinimumWidthCenteredOnANarrowBar(t *testing.T) {
	width := 2*sideWidth + 2*int(token.PadRow.Px()) + 2*int(token.GapControl.Px()) + int(token.CommandCenterMinWidth.Px())
	panel, bar := panelAndBar(t, width)
	if bar.W >= token.QuickInputMinWidth.Px() {
		t.Fatalf("bar is %v wide; the test needs it narrower than %v", bar.W, token.QuickInputMinWidth.Px())
	}
	if panel.W != token.QuickInputMinWidth.Px() {
		t.Fatalf("panel is %v wide, want the minimum %v", panel.W, token.QuickInputMinWidth.Px())
	}
	if d := (panel.X + panel.W/2) - (bar.X + bar.W/2); math.Abs(float64(d)) > 1 {
		t.Fatalf("panel is off the bar centre by %v", d)
	}
	if panel.X < 0 || panel.X+panel.W > float32(width) {
		t.Fatalf("panel %+v leaves the window", panel)
	}
}

func TestPanelIsCenteredBelowTheTitleBarWithoutACommandCenter(t *testing.T) {
	tt := ui.NewTester(func() { View(panelLabel, NewState(), static([]Item{{Label: "Go"}}), Options{}) }, testWidth, testHeight)
	tt.Frame()
	p, ok := tt.AccessByRole(ui.RoleDialog, panelLabel)
	if !ok {
		t.Fatal("no quick input panel")
	}
	if p.Bounds.W != token.QuickInputWidth.Px() || p.Bounds.Y != token.TitleBarHeight.Px()+token.OffsetQuickOpen.Px() {
		t.Fatalf("panel %+v, want %v wide at y %v", p.Bounds, token.QuickInputWidth.Px(), token.TitleBarHeight.Px()+token.OffsetQuickOpen.Px())
	}
	if d := p.Bounds.X + p.Bounds.W/2 - testWidth/2; math.Abs(float64(d)) > 1 {
		t.Fatalf("panel is off the window centre by %v", d)
	}
}

func TestAnchoredPanelStaysInsideTheWindow(t *testing.T) {
	f, ok := anchored(ui.Rect{X: 10, Y: 6, W: 100, H: 22}, ui.Rect{W: 400, H: 300})
	if !ok || f.x < 0 || f.x+f.w > 400 || f.w != token.QuickInputMinWidth.Px() {
		t.Fatalf("frame %+v ok %v", f, ok)
	}
	if _, ok := anchored(ui.Rect{}, ui.Rect{W: 400, H: 300}); ok {
		t.Fatal("a missing bar anchors the panel")
	}
}

func TestLongLabelWithoutDescriptionIsNotCappedAtHalfThePanel(t *testing.T) {
	const long = "Current Line: 1, Character: 1. Type a line number between 1 and 101 to navigate to."
	tt := ui.NewTester(func() { View("Go to Line", NewState(), static([]Item{{Label: long}}), Options{}) }, testWidth, testHeight)
	tt.Frame()
	text, ok := tt.AccessByRole(ui.RoleText, long)
	if !ok {
		t.Fatal("the label is not shown")
	}
	if half := token.QuickInputWidth.Px() / 2; text.Bounds.W <= half {
		t.Fatalf("label is %v wide, want more than half the panel (%v)", text.Bounds.W, half)
	}
}

func TestClosesWhenTheWindowDeactivates(t *testing.T) {
	closed := false
	tt := ui.NewTester(func() {
		View("Go to File", NewState(), static([]Item{{Label: "a.go"}}), Options{OnClose: func() { closed = true }})
	}, testWidth, testHeight)
	tt.Frame()
	tt.SetWindowActive(false)
	tt.Frame()
	if !closed {
		t.Fatal("a quick input stays open in an inactive window")
	}
}

func TestFocusMovesInAtOnceAndReturnsToTheOpener(t *testing.T) {
	const fieldLabel = "Notes"
	text := ui.NewSignal("")
	open := ui.NewSignal(false)
	tt := ui.NewTester(func() {
		ui.TextInputBase(text).Label(fieldLabel)
		ui.Show(open, func() {
			View("Go to File", NewState(), static([]Item{{Label: "a.go"}}), Options{OnClose: func() { open.Set(false) }})
		})
	}, testWidth, testHeight)
	tt.Frame()
	notes, _ := tt.AccessNamed(fieldLabel)
	tt.ClickAt(notes.Bounds.Center())
	tt.Frame()
	open.Set(true)
	tt.Frame()
	tt.Type("x")
	if got := text.Peek(); got != "" {
		t.Fatalf("typing went to the field behind the quick input: %q", got)
	}
	tt.Key(0, ui.KeyEscape)
	tt.Frame()
	tt.Frame()
	if !tt.Focused(fieldLabel) {
		t.Fatal("Escape did not give the focus back to the field that had it")
	}
	tt.Type("y")
	if got := text.Peek(); got != "y" {
		t.Fatalf("the field did not get the typing back: %q", got)
	}
}

func TestClickingARowKeepsTheFocusInTheInput(t *testing.T) {
	items := []Item{{Label: "a.go"}, {Label: "b.go"}}
	st := NewState()
	accepted := none
	tt := ui.NewTester(func() {
		View("Go to File", st, static(items), Options{OnAccept: func(i int, _ bool) { accepted = i }})
	}, testWidth, testHeight)
	tt.Frame()
	row, _ := tt.AccessNamed("b.go")
	tt.ClickAt(row.Bounds.Center())
	tt.Frame()
	if accepted != 1 {
		t.Fatalf("a click on a row accepted %d, want 1", accepted)
	}
	tt.Type("z")
	if got := st.Query.Peek(); got != "z" {
		t.Fatalf("the typing did not reach the input after a click on a row: %q", got)
	}
}

func TestRowActionRunsWithoutAcceptingTheRow(t *testing.T) {
	const more = "More Actions"
	items := []Item{{Label: "main", Action: &Action{Label: more}}, {Label: "dev", Action: &Action{Label: more}}}
	accepted, pressed := none, none
	tt := ui.NewTester(func() {
		View("Checkout", NewState(), static(items), Options{
			OnAccept: func(i int, _ bool) { accepted = i },
			OnAction: func(i int) { pressed = i },
		})
	}, testWidth, testHeight)
	tt.Frame()
	shown := 0
	for _, a := range tt.AccessAll() {
		if a.Name == more {
			shown++
		}
	}
	if shown != 1 {
		t.Fatalf("%d row actions show, want only the selected row's", shown)
	}
	if err := tt.Click(more); err != nil {
		t.Fatal(err)
	}
	tt.Frame()
	if pressed != 0 || accepted != none {
		t.Fatalf("action pressed %d accepted %d, want the action of row 0 and no accept", pressed, accepted)
	}
}

func TestTypingSelectsTheFirstRow(t *testing.T) {
	items := []Item{{Label: "a.go"}, {Label: "b.go"}}
	st := NewState()
	tt := ui.NewTester(func() { View("Go to File", st, static(items), Options{}) }, testWidth, testHeight)
	tt.Frame()
	tt.Key(0, ui.KeyDown)
	if got := st.Selected.Peek(); got != 1 {
		t.Fatalf("Down selected %d, want 1", got)
	}
	tt.Type("a")
	if got := st.Selected.Peek(); got != 0 {
		t.Fatalf("typing left row %d selected, want 0", got)
	}
}
