package largefile

import (
	"bytes"
	"testing"
	"time"

	"github.com/egoist/mygo/ui"
)

const (
	farFileBytes = 48 << 20
	farLine      = "0123456789 a line of text\n"
	jumpWait     = 10 * time.Second
)

func newViewState(t *testing.T, d *Doc) (*State, *ui.Tester) {
	t.Helper()
	s := &State{Doc: d}
	tt := ui.NewTester(func() { View(s) }, testViewW, testViewH)
	s.Focus()
	tt.Frame()
	return s, tt
}

func TestGutterNumbersFillInAfterJumpingToTheEnd(t *testing.T) {
	d := openTemp(t, bytes.Repeat([]byte(farLine), farFileBytes/len(farLine)))
	s, tt := newViewState(t, d)
	tt.Key(ui.Cmd, ui.KeyDown)
	deadline := time.Now().Add(jumpWait)
	for d.IndexPending() && time.Now().Before(deadline) {
		time.Sleep(indexPoll)
	}
	tt.Frame()
	if !s.frame.numbered {
		done, total, _ := d.Indexing()
		t.Fatalf("the gutter still shows ? at the end of the file: indexed %d of %d bytes", done, total)
	}
}

func TestPositionCountsCharacters(t *testing.T) {
	d := openTemp(t, []byte("one\n日本語abc\n"))
	waitIndexed(t, d)
	s, tt := newViewState(t, d)
	tt.Key(0, ui.KeyDown)
	tt.Key(0, ui.KeyHome)
	tt.Key(0, ui.KeyRight)
	tt.Key(0, ui.KeyRight)
	if p := s.Position(); p != (Position{Line: 2, Column: 3, Numbered: true}) {
		t.Fatalf("position %+v, want line 2 column 3", p)
	}
	tt.Key(0, ui.KeyEnd)
	if p := s.Position(); p.Column != 7 {
		t.Fatalf("column at the end of the line = %d, want 7", p.Column)
	}
}

func TestGoToLandsOnTheLineAndColumn(t *testing.T) {
	d := openTemp(t, []byte("one\n日本語abc\nthree\n"))
	s, tt := newViewState(t, d)
	counted := false
	s.WhenCounted(func() { counted = true })
	deadline := time.Now().Add(jumpWait)
	for !counted && time.Now().Before(deadline) {
		tt.Frame()
		time.Sleep(indexPoll)
	}
	if !counted {
		t.Fatal("the lines were not counted")
	}
	if got := s.LineChars(1); got != 6 {
		t.Fatalf("LineChars(1) = %d, want 6", got)
	}
	s.GoTo(2, 4)
	if want := int64(len("one\n") + len("日本語")); s.Caret != want || s.Anchor != want {
		t.Fatalf("caret %d anchor %d, want %d", s.Caret, s.Anchor, want)
	}
	if p := s.Position(); p != (Position{Line: 2, Column: 4, Numbered: true}) {
		t.Fatalf("position %+v", p)
	}
}
