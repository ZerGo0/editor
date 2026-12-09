package largefile

import (
	"slices"
	"testing"
	"time"

	"github.com/ZerGo0/editor/internal/findwidget"
	"github.com/ZerGo0/editor/internal/testutil"
	"github.com/egoist/mygo/ui"
)

func TestFindBarSearchesAndCloses(t *testing.T) {
	d := openTemp(t, []byte("alpha\nbeta\ngamma\n"))
	waitIndexed(t, d)
	s := &State{Doc: d}
	tt := ui.NewTester(func() { View(s) }, testViewW, testViewH)
	s.openFind()
	tt.Frame()
	if _, ok := tt.AccessByRole(ui.RoleSearch, "Find"); !ok {
		t.Fatal("find bar is not shown")
	}
	tt.Type("beta")
	tt.Key(0, ui.KeyEnter)
	waitFound(t, tt, s)
	if a, b := s.selection(); a != 6 || b != 10 {
		t.Fatalf("selection %d..%d, want 6..10", a, b)
	}
	if err := tt.Click("Match Case"); err != nil {
		t.Fatal(err)
	}
	if !s.find.matchCase.Peek() {
		t.Fatal("Match Case did not toggle")
	}
	for _, name := range []string{"Previous Match", "Next Match", "Close"} {
		if _, ok := tt.AccessNamed(name); !ok {
			t.Errorf("find bar has no %q button", name)
		}
	}
	if err := tt.Click("Close"); err != nil {
		t.Fatal(err)
	}
	if s.find.open.Peek() {
		t.Fatal("Close left the find bar open")
	}
}

func TestFindBarUsesTheSharedOptionsAndHistory(t *testing.T) {
	d := openTemp(t, []byte("Beta\nbeta\n"))
	waitIndexed(t, d)
	sh := findwidget.NewShared()
	sh.MatchCase.Set(true)
	s := &State{Doc: d, Find: sh}
	tt := ui.NewTester(func() { View(s) }, testViewW, testViewH)
	s.openFind()
	tt.Frame()
	tt.Type("beta")
	tt.Key(0, ui.KeyEnter)
	waitFound(t, tt, s)
	if a, b := s.selection(); a != 5 || b != 9 {
		t.Fatalf("selection %d..%d, want 5..9: the shared Match Case is off", a, b)
	}
	if got := sh.History.Entries(); !slices.Equal(got, []string{"beta"}) {
		t.Fatalf("shared history %q, want the query", got)
	}
}

func TestFindBarStepsWithTheSharedKeys(t *testing.T) {
	d := openTemp(t, []byte("beta\nbeta\n"))
	waitIndexed(t, d)
	sh := findwidget.NewShared()
	sh.Steps = testutil.F3FindSteps
	s := &State{Doc: d, Find: sh}
	tt := ui.NewTester(func() { View(s) }, testViewW, testViewH)
	s.openFind()
	tt.Frame()
	tt.Type("beta")
	tt.Key(0, ui.KeyEnter)
	waitFound(t, tt, s)
	tt.Key(0, ui.KeyF3)
	waitFound(t, tt, s)
	if a, b := s.selection(); a != 5 || b != 9 {
		t.Fatalf("selection %d..%d after F3, want the next match 5..9", a, b)
	}
}

func TestFindBarMultilineQuery(t *testing.T) {
	d := openTemp(t, []byte("alpha\r\nbeta\r\ngamma\r\n"))
	waitIndexed(t, d)
	s := &State{Doc: d}
	tt := ui.NewTester(func() { View(s) }, testViewW, testViewH)
	s.openFind()
	tt.Frame()
	tt.Type("beta")
	tt.Frame()
	tt.Key(ui.Ctrl, ui.KeyEnter)
	tt.Frame()
	tt.Type("gamma")
	tt.Frame()
	if got := s.find.query.Peek(); got != "beta\ngamma" {
		t.Fatalf("query %q, want Ctrl+Enter to insert a newline", got)
	}
	tt.Key(0, ui.KeyEnter)
	waitFound(t, tt, s)
	if a, b := s.selection(); a != 7 || b != 18 {
		t.Fatalf("selection %d..%d, want 7..18 across the CRLF", a, b)
	}
	tt.Key(ui.Shift, ui.KeyEnter)
	waitFound(t, tt, s)
	if a, b := s.selection(); a != 7 || b != 18 {
		t.Fatalf("selection %d..%d after Shift+Enter, want the only match 7..18", a, b)
	}
}

func TestFindBarWrapsAroundOverChunks(t *testing.T) {
	data := scanData(3)
	copy(data[findChunk+5:], "wrapNeedle")
	d := openTemp(t, data)
	waitIndexed(t, d)
	s := &State{Doc: d}
	tt := ui.NewTester(func() { View(s) }, testViewW, testViewH)
	s.Anchor, s.Caret = d.Len(), d.Len()
	s.openFind()
	tt.Frame()
	tt.Type("wrapneedle")
	tt.Key(0, ui.KeyEnter)
	waitFound(t, tt, s)
	if a, b := s.selection(); a != findChunk+5 || b != findChunk+15 {
		t.Fatalf("forward wrap selection %d..%d, want %d..%d", a, b, findChunk+5, findChunk+15)
	}
	s.Anchor, s.Caret = 0, 0
	tt.Key(ui.Shift, ui.KeyEnter)
	waitFound(t, tt, s)
	if a, b := s.selection(); a != findChunk+5 || b != findChunk+15 {
		t.Fatalf("backward wrap selection %d..%d, want %d..%d", a, b, findChunk+5, findChunk+15)
	}
}

func waitFound(t *testing.T, tt *ui.Tester, s *State) {
	t.Helper()
	deadline := time.Now().Add(indexWait)
	for time.Now().Before(deadline) {
		tt.Frame()
		if s.find.status == "" {
			return
		}
		time.Sleep(indexPoll)
	}
	t.Fatal("search did not finish")
}
