package gitui

import (
	"os"
	"path/filepath"
	"strings"
	"testing"
	"time"

	"github.com/ZerGo0/editor/internal/git"
	"github.com/egoist/mygo/ui"
	"github.com/egoist/mygo/ui/editor"
)

const (
	indexText  = "a\nb\nc\nd\ne\n"
	editedText = "a\nB\nc\nD\ne\n"
)

func newEditorGit(t *testing.T, files []git.FileStatus, shows map[string]string, text string) (*Git, *fakeHost, *fakeRepo, string) {
	t.Helper()
	r := &fakeRepo{status: &git.Status{Branch: "main", OID: "head1", Files: files}, shows: shows}
	g, h := newFakeGit(t, r)
	abs := g.paths.abs("a.go")
	h.active, h.editor = abs, &editor.State{Buffer: editor.NewBuffer(text)}
	h.drain(t, func() bool { return g.Base(abs) != nil })
	return g, h, r, abs
}

func TestBaseFollowsTheIndex(t *testing.T) {
	t.Parallel()
	ui.TakeTurn(t)
	files := []git.FileStatus{{Path: "a.go", Index: '.', WorkTree: 'M'}, {Path: "c.go", Conflict: true, Index: 'U', WorkTree: 'U'}}
	g, h, r, abs := newEditorGit(t, files, map[string]string{":a.go": "one\n", ":c.go": "x\n"}, "one\n")
	if g.Base(g.paths.abs("c.go")) != nil {
		t.Fatal("a file in conflict has a base")
	}
	if err := os.MkdirAll(r.MetaDir(), 0o755); err != nil {
		t.Fatal(err)
	}
	if err := os.WriteFile(filepath.Join(r.MetaDir(), indexFileName), []byte("changed"), 0o644); err != nil {
		t.Fatal(err)
	}
	r.mu.Lock()
	r.shows[":a.go"] = "two\n"
	r.status = &git.Status{Branch: "main", OID: "head1", Files: files}
	r.mu.Unlock()
	g.refreshNow()
	h.drain(t, func() bool { b := g.Base(abs); return b != nil && b.String() == "two\n" })
}

func TestQuickDiffPeekStepsAndWraps(t *testing.T) {
	t.Parallel()
	ui.TakeTurn(t)
	g, h, _, _ := newEditorGit(t, nil, map[string]string{":a.go": indexText}, editedText)
	for _, want := range []int{0, 1, 0} {
		g.Run(showNextChangeCommand)
		if !g.change.open.Peek() || g.change.index.Peek() != want {
			t.Fatalf("next: open %v index %d, want %d", g.change.open.Peek(), g.change.index.Peek(), want)
		}
	}
	g.Run(showPreviousChangeCommand)
	if g.change.index.Peek() != 1 || h.editor.CursorPos().Line != 3 {
		t.Fatalf("previous: index %d caret %d", g.change.index.Peek(), h.editor.CursorPos().Line)
	}
	if got := changeDetail(0, 2); got != "Git Local Changes (Working Tree) - 1 of 2 changes" {
		t.Errorf("detail = %q", got)
	}
	if got := changeDetail(0, 1); got != "Git Local Changes (Working Tree) - 1 of 1 change" {
		t.Errorf("detail = %q", got)
	}
}

func TestQuickDiffPeekStageAndRevert(t *testing.T) {
	t.Parallel()
	ui.TakeTurn(t)
	g, h, r, abs := newEditorGit(t, nil, map[string]string{":a.go": indexText}, editedText)
	h.editor.GoTo(editor.Pos{Line: 1})
	g.Run("git.showChange")
	s := &g.change
	g.stageChange(s, s.diff.Hunks()[0])
	h.drain(t, func() bool { return r.called("apply cached true reverse false") })
	if p := r.lastPatch(); !strings.Contains(p, "+B") || strings.Contains(p, "+D") {
		t.Fatalf("patch = %q", p)
	}
	g.Run("git.showChange")
	g.revertChange(s, s.diff.Hunks()[0])
	if got := h.editor.Buffer.String(); got != "a\nb\nc\nD\ne\n" || len(h.saved) != 1 || h.saved[0] != abs || s.open.Peek() {
		t.Fatalf("buffer %q saved %v open %v", got, h.saved, s.open.Peek())
	}
}

func TestSelectedRanges(t *testing.T) {
	t.Parallel()
	ui.TakeTurn(t)
	g, h, r, abs := newEditorGit(t, nil, map[string]string{":a.go": "a\nb\nc\n"}, "a\nB\nC\n")
	buf := h.editor.Buffer
	h.editor.Select(lineOffset(buf, 2), lineOffset(buf, 2))
	g.Run(stageSelectedRangesCommand)
	h.drain(t, func() bool { return r.called("apply cached true reverse false") })
	if p := r.lastPatch(); !strings.Contains(p, "+C") || strings.Contains(p, "+B") {
		t.Fatalf("patch = %q", p)
	}
	h.editor.Select(lineOffset(buf, 0), lineOffset(buf, 0))
	g.Run(revertSelectedRangesCommand)
	if len(h.notes) != 1 || h.notes[0] != noChangesInSelection {
		t.Fatalf("notes = %v", h.notes)
	}
	h.editor.Select(lineOffset(buf, 1), lineOffset(buf, 1))
	g.Run(revertSelectedRangesCommand)
	if got := buf.String(); got != "a\nb\nc\n" || len(h.saved) != 1 || h.saved[0] != abs {
		t.Fatalf("buffer %q saved %v", got, h.saved)
	}
}

func TestIntersectHunk(t *testing.T) {
	t.Parallel()
	ui.TakeTurn(t)
	h := editor.DiffHunk{OldStart: 2, OldEnd: 5, NewStart: 2, NewEnd: 5}
	if got, ok := intersectHunk(h, lineSpan{3, 3}); !ok || got != (editor.DiffHunk{OldStart: 3, OldEnd: 4, NewStart: 3, NewEnd: 4}) {
		t.Errorf("same size = %+v %v", got, ok)
	}
	uneven := editor.DiffHunk{OldStart: 2, OldEnd: 3, NewStart: 2, NewEnd: 5}
	if got, ok := intersectHunk(uneven, lineSpan{4, 9}); !ok || got != (editor.DiffHunk{OldStart: 2, OldEnd: 3, NewStart: 4, NewEnd: 5}) {
		t.Errorf("uneven = %+v %v", got, ok)
	}
	deletion := editor.DiffHunk{OldStart: 2, OldEnd: 4, NewStart: 2, NewEnd: 2}
	if _, ok := intersectHunk(deletion, lineSpan{1, 1}); !ok {
		t.Error("deletion below the line is not selected")
	}
	if _, ok := intersectHunk(h, lineSpan{6, 7}); ok {
		t.Error("unrelated lines intersect")
	}
}

func TestBlameStatus(t *testing.T) {
	t.Parallel()
	ui.TakeTurn(t)
	when := time.Now().Add(-3 * 24 * time.Hour)
	shows := map[string]string{"head1:a.go": "a\nb\nc\n", ":a.go": "a\nS\nc\n"}
	g, h, r, abs := newEditorGit(t, []git.FileStatus{{Path: "a.go", Index: 'M', WorkTree: 'M'}}, shows, "a\nS\nc\nW\n")
	r.blame = []git.BlameLine{{Line: 1, OID: "0123456789abcdef", Author: "Ada", Time: when, Summary: "first"}, {Line: 3, OID: "fedcba9876543210", Author: "Bob", Time: when}}
	h.drain(t, func() bool { _, ok := g.caretBlameAt(abs, h.editor); return ok })
	cases := map[int]string{0: "Ada (3 days ago)", 1: notCommittedStagedText, 2: "Bob (3 days ago)", 3: notCommittedText}
	for line, want := range cases {
		h.editor.GoTo(editor.Pos{Line: line})
		b, _ := g.caretBlameAt(abs, h.editor)
		got := b.text
		if b.committed() {
			got = g.formatBlame(g.settings.Peek().BlameStatusTemplate, b.line, time.Now())
		}
		if got != want {
			t.Errorf("line %d = %q, want %q", line, got, want)
		}
	}
	bl := r.blame[0]
	if got := g.formatBlame("${hashShort} ${subject} ${unknown}", bl, time.Now()); got != "0123456 first ${unknown}" {
		t.Errorf("tokens = %q", got)
	}
}

func TestBlameStatusReusesTheBase(t *testing.T) {
	t.Parallel()
	ui.TakeTurn(t)
	files := []git.FileStatus{{Path: "a.go", Index: '.', WorkTree: 'M'}}
	g, h, r, abs := newEditorGit(t, files, map[string]string{":a.go": "a\nb\nc\n"}, "a\nB\nc\n")
	r.blame = []git.BlameLine{{Line: 1, OID: "0123456789abcdef", Author: "Ada", Time: time.Now()}, {Line: 3, OID: "fedcba9876543210", Author: "Bob", Time: time.Now()}}
	h.drain(t, func() bool { _, ok := g.caretBlameAt(abs, h.editor); return ok })
	h.editor.GoTo(editor.Pos{Line: 2})
	b, _ := g.caretBlameAt(abs, h.editor)
	if !b.committed() || b.line.Author != "Bob" {
		t.Errorf("line 2 = %+v, want the blame of Bob", b)
	}
}

func TestFromNow(t *testing.T) {
	t.Parallel()
	ui.TakeTurn(t)
	now := time.Now()
	day := 24 * time.Hour
	for d, want := range map[time.Duration]string{
		10 * time.Second: "now", 45 * time.Second: "45 seconds ago", time.Minute: "1 minute ago", 2 * time.Hour: "2 hours ago",
		8 * day: "1 week ago", 40 * day: "1 month ago", 800 * day: "2 years ago",
	} {
		if got := fromNow(now.Add(-d), now); got != want {
			t.Errorf("%v = %q, want %q", d, got, want)
		}
	}
}

func TestDiffTitles(t *testing.T) {
	t.Parallel()
	ui.TakeTurn(t)
	files := []git.FileStatus{{Path: "gone.go", Index: '.', WorkTree: 'D'}}
	g, _ := newFakeGit(t, &fakeRepo{status: &git.Status{Branch: "main", OID: "head1", Files: files}})
	for src, want := range map[diffSource]string{
		{kind: diffWorkTree, path: "x/a.go"}:  "a.go (Working Tree)",
		{kind: diffStaged, path: "a.go"}:      "a.go (Index)",
		{kind: diffUntracked, path: "a.go"}:   "a.go (Untracked)",
		{kind: diffWorkTree, path: "gone.go"}: "gone.go (Deleted)",
	} {
		if got := g.diffTitle(src); got != want {
			t.Errorf("%+v = %q, want %q", src, got, want)
		}
	}
}
