package workspace

import (
	"testing"
	"time"

	"github.com/ZerGo0/editor/internal/document"
	"github.com/ZerGo0/editor/internal/gotoline"
	"github.com/egoist/mygo/ui"
	"github.com/egoist/mygo/ui/editor"
)

const (
	largeTestLimit = 64
	largeWait      = 10 * time.Second
	largePoll      = time.Millisecond
)

func newLargeGoToLineBed(t *testing.T) *goToLineBed {
	t.Helper()
	limit := document.EditLimit
	document.EditLimit = largeTestLimit
	t.Cleanup(func() { document.EditLimit = limit })
	b := newGoToLineBed(t)
	if e := b.w.docs[b.tab.Path]; e == nil || e.doc == nil || e.doc.Large == nil {
		t.Fatal("the file did not open in large-file mode")
	}
	return b
}

func (b *goToLineBed) waitText(t *testing.T, text string) {
	t.Helper()
	deadline := time.Now().Add(largeWait)
	for !b.hasText(text) {
		if time.Now().After(deadline) {
			t.Fatalf("no %q in %v", text, b.tt.Texts())
		}
		time.Sleep(largePoll)
		b.settle()
	}
}

func TestGoToLineWorksInLargeFileMode(t *testing.T) {
	b := newLargeGoToLineBed(t)
	b.waitText(t, "Ln 1, Col 1")
	b.press(ui.Ctrl, ui.KeyG)
	if _, ok := b.quickInput(); !ok || b.hasText(gotoline.NoEditor) {
		t.Fatalf("Go to Line has no line prompt in large-file mode: %v", b.tt.Texts())
	}
	b.type_("40:3")
	b.waitText(t, "Go to line 40 and character 3.")
	b.press(0, ui.KeyEnter)
	b.waitText(t, "Ln 40, Col 3")
	if _, ok := b.quickInput(); ok {
		t.Fatal("Enter left the quick input open")
	}
	if u := b.tt.Untracked(); len(u) != 0 {
		t.Fatalf("untracked reads: %v", u)
	}
	if w := b.tt.OwnedWrites(); len(w) != 0 {
		t.Fatalf("writes while a binding runs: %v", w)
	}
}

func TestGoToLineRejectsLinesPastTheEndOfALargeFile(t *testing.T) {
	b := newLargeGoToLineBed(t)
	b.open(t)
	b.type_("999")
	b.waitText(t, gotoline.Prompt(1, 1, goToLineLines+1))
	b.press(0, ui.KeyEnter)
	if _, ok := b.quickInput(); !ok {
		t.Fatal("Enter closed the quick input for a line past the end")
	}
	if !b.hasText("Ln 1, Col 1") {
		t.Fatalf("the position changed: %v", b.tt.Texts())
	}
}

func TestGoToLineClampsAColumnPastTheEndInALargeFile(t *testing.T) {
	b := newLargeGoToLineBed(t)
	b.open(t)
	b.type_("40:99")
	b.waitText(t, "Go to line 40.")
	b.press(0, ui.KeyEnter)
	b.waitText(t, "Ln 40, Col 8")
}

func TestStatusColumnCountsCharacters(t *testing.T) {
	b := newGoToLineBed(t)
	b.tab.Editor.GoTo(editor.Pos{Line: accentedLine - 1})
	b.settle()
	b.press(0, ui.KeyRight)
	b.press(0, ui.KeyRight)
	if !b.hasText("Ln 3, Col 3") {
		t.Fatalf("no Ln 3, Col 3 in %v", b.tt.Texts())
	}
}
