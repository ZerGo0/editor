package largefile

import (
	"bytes"
	"context"
	"math"
	"testing"
	"time"

	"github.com/egoist/mygo/ui"
)

func TestUndoAfterSaveRestoresTheText(t *testing.T) {
	stubFreeSpace(t, math.MaxUint64)
	d := openTemp(t, []byte("line 1\nline 2\n"))
	waitIndexed(t, d)
	s, tt := newViewState(t, d)
	tt.Key(ui.Cmd, ui.KeyUp)
	tt.Type("R")
	if err := d.Save(context.Background(), nil); err != nil {
		t.Fatal(err)
	}
	tt.Key(ui.Cmd, ui.KeyZ)
	if got := string(content(t, d)); got != "line 1\nline 2\n" || s.Caret != 0 {
		t.Fatalf("after undo: %q caret %d", got, s.Caret)
	}
	if !d.Modified() {
		t.Fatal("the undone text is not marked as modified")
	}
	tt.Key(ui.Cmd|ui.Shift, ui.KeyZ)
	if got := string(content(t, d)); got != "Rline 1\nline 2\n" {
		t.Fatalf("after redo: %q", got)
	}
	if d.Modified() {
		t.Fatal("the saved text is marked as modified after redo")
	}
}

func TestPositionRecoversAfterSavingWhileIndexing(t *testing.T) {
	stubFreeSpace(t, math.MaxUint64)
	d := openTemp(t, bytes.Repeat([]byte(farLine), farFileBytes/len(farLine)))
	s, tt := newViewState(t, d)
	tt.Key(ui.Cmd, ui.KeyUp)
	tt.Type("Q")
	if err := d.Save(context.Background(), nil); err != nil {
		t.Fatal(err)
	}
	before := s.Revision()
	deadline := time.Now().Add(jumpWait)
	for !s.Position().Numbered && time.Now().Before(deadline) {
		time.Sleep(indexPoll)
	}
	p := s.Position()
	if !p.Numbered || p.Line != 1 || p.Column != 2 {
		t.Fatalf("position %+v after the save, want line 1 column 2", p)
	}
	for s.Revision() == before && time.Now().Before(deadline) {
		tt.Frame()
		time.Sleep(indexPoll)
	}
	if s.Revision() == before {
		t.Fatal("the revision did not change when the index caught up")
	}
}

func TestFindButtonsAreDisabledWithoutMatches(t *testing.T) {
	d := openTemp(t, []byte("alpha\nbeta\n"))
	waitIndexed(t, d)
	s := &State{Doc: d}
	tt := ui.NewTester(func() { View(s) }, testViewW, testViewH)
	s.openFind()
	tt.Frame()
	for _, name := range []string{"Previous Match", "Next Match"} {
		if info, ok := tt.AccessNamed(name); !ok || !info.Disabled {
			t.Fatalf("%s is enabled with an empty query", name)
		}
	}
	tt.Type("zzqq")
	tt.Key(0, ui.KeyEnter)
	deadline := time.Now().Add(indexWait)
	for s.find.status != statusNone && time.Now().Before(deadline) {
		tt.Frame()
		time.Sleep(indexPoll)
	}
	tt.Frame()
	for _, name := range []string{"Previous Match", "Next Match"} {
		if info, ok := tt.AccessNamed(name); !ok || !info.Disabled {
			t.Fatalf("%s is enabled with no matches", name)
		}
	}
	tt.Key(0, ui.KeyBackspace)
	tt.Frame()
	for _, name := range []string{"Previous Match", "Next Match"} {
		if info, ok := tt.AccessNamed(name); !ok || info.Disabled {
			t.Fatalf("%s is disabled after the query changed", name)
		}
	}
}
