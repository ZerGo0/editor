package symbolnav

import (
	"testing"
	"time"

	"github.com/ZerGo0/editor/internal/ghshared/ghtest"
	"github.com/ZerGo0/editor/internal/search/finder"
	"github.com/ZerGo0/editor/internal/testutil"
	"github.com/egoist/mygo/ui"
)

const (
	peekDelay      = time.Second
	peekOutsideX   = 10
	peekOutsideY   = 5
	peekFirstLine  = 0
	peekSecondLine = 1
)

func previewLine(t *testing.T, p *Peek) int {
	t.Helper()
	st := p.preview.state.Peek().st
	if st == nil {
		t.Fatal("no preview editor")
	}
	return st.CursorPos().Line
}

func TestPeekKeysStepOpenAndDismiss(t *testing.T) {
	root := t.TempDir()
	testutil.WriteFiles(t, root, map[string]string{"a.go": "foo\nfoo\n"})
	h := ghtest.NewFakeHost(root, t.TempDir())
	var opened []finder.OpenOptions
	focused := 0
	p, tt := peekBedWith(t, h, Env{Host: h, Open: func(_ finder.Location, o finder.OpenOptions) { opened = append(opened, o) }, Focus: func() { focused++ }})
	if u := tt.Untracked(); len(u) != 0 {
		t.Fatalf("untracked reads %q", u)
	}
	if !tt.HasText("a.go") || !tt.HasText("References (2)") {
		t.Fatal("the header does not name the file and the count")
	}
	if got := previewLine(t, p); got != peekFirstLine {
		t.Fatalf("the preview shows line %d, want the match under the caret", got)
	}
	p.Step(1)
	tt.Frame()
	if got := previewLine(t, p); got != peekSecondLine {
		t.Fatalf("Step shows line %d, want the next match", got)
	}
	tt.Key(0, ui.KeyUp)
	tt.Frame()
	if got := previewLine(t, p); got != peekFirstLine {
		t.Fatalf("Up in the focused results shows line %d, want the first match", got)
	}
	tt.Key(ui.Cmd, ui.KeyEnter)
	tt.Frame()
	if p.Visible() || len(opened) != 1 || !opened[0].Side {
		t.Fatalf("Cmd+Enter: peek %v, opened %+v", p.Visible(), opened)
	}
	showPeek(t, h, p, tt)
	tt.Key(0, ui.KeyEscape)
	tt.Frame()
	if p.Visible() || focused != 1 {
		t.Fatalf("Escape: peek %v, editor focused %d times", p.Visible(), focused)
	}
	showPeek(t, h, p, tt)
	tt.ClickAt(ui.Point{X: peekOutsideX, Y: peekOutsideY})
	tt.Frame()
	if p.Visible() || focused != 1 {
		t.Fatalf("a press outside: peek %v, editor focused %d times", p.Visible(), focused)
	}
}

func TestPeekWaitsForItsDelayWhileLoading(t *testing.T) {
	root := t.TempDir()
	h := ghtest.NewFakeHost(root, t.TempDir())
	p := New(Env{Host: h, Open: func(finder.Location, finder.OpenOptions) {}, Focus: func() {}})
	area := ui.Rect{W: peekTestW, H: peekTestH}
	tt := ui.NewTester(func() { p.View(func() Anchor { return Anchor{Area: area, Top: peekLineTop, Bottom: peekLineEnd} }) }, peekTestW, peekTestH)
	p.Begin(References, "foo", peekDelay)
	tt.Frame()
	if _, ok := tt.AccessByRole(ui.RoleDialog, peekLabel); ok {
		t.Fatal("the peek showed before its delay")
	}
	tt.Advance(peekDelay)
	tt.Frame()
	if _, ok := tt.AccessByRole(ui.RoleDialog, peekLabel); !ok || !tt.HasText(loadingLabel) {
		t.Fatal("the loading peek did not show after its delay")
	}
}
