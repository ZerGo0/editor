package bracketcolor

import (
	"context"
	"strings"
	"testing"

	"github.com/egoist/mygo/ui/editor"
)

const (
	testChunkSize   = 3
	bigFileLines    = 30000
	windowLines     = 50
	maxWindowAllocs = 1000
)

type chunkedText string

func (c chunkedText) Len() int       { return len(c) }
func (c chunkedText) LineCount() int { return strings.Count(string(c), "\n") + 1 }
func (c chunkedText) LineStart(i int) int {
	n := 0
	for range i {
		n += strings.IndexByte(string(c[n:]), '\n') + 1
	}
	return n
}
func (c chunkedText) Chunks(start, end int, fn func(text string) bool) {
	for a := start; a < end; a += testChunkSize {
		if !fn(string(c[a:min(a+testChunkSize, end)])) {
			return
		}
	}
}

func depthsIn(t *testing.T, src string, lang *editor.Language, from, to int) string {
	t.Helper()
	got, err := Scan(context.Background(), chunkedText(src), lang, from, to)
	if err != nil {
		t.Fatal(err)
	}
	out := []byte(strings.Repeat(".", len(src)))
	for _, b := range got {
		if src[b.Offset] != b.Char {
			t.Fatalf("bracket at %d is %q, text has %q", b.Offset, b.Char, src[b.Offset])
		}
		switch {
		case b.Unexpected:
			out[b.Offset] = '!'
		default:
			out[b.Offset] = byte('0' + b.Depth)
		}
	}
	return string(out)
}

func TestScanDepths(t *testing.T) {
	goLang := editor.LanguageNamed("Go")
	for _, tc := range []struct {
		name, src, want string
		from, to        int
	}{
		{name: "nests and skips strings and comments", src: "f(a[b{c}]) // (x\ns := \"(\" + g()\n)", want: ".0.1.2.210...................00.!", to: 2},
		{name: "across lines and mismatch", src: "{\n  (]\n}", want: "0...1!.0", to: 2},
		{name: "only the lines asked for, with their depth", src: "{\n  f(a[0])\n  \"{\"\n}\n{", want: ".....1.2.21..........", from: 1, to: 2},
	} {
		if got := depthsIn(t, tc.src, goLang, tc.from, tc.to); got != tc.want {
			t.Fatalf("%s: depths\n got %s\nwant %s", tc.name, got, tc.want)
		}
	}
}

func TestScanOfAWindowDoesNotAllocatePerLineOfTheFile(t *testing.T) {
	goLang := editor.LanguageNamed("Go")
	snap := editor.NewBuffer(strings.Repeat("func f(a []int) {\n\tg(a[0]) // (\n}\n", bigFileLines/3)).Snapshot()
	last := snap.LineCount() - 1
	var got []Bracket
	allocs := testing.AllocsPerRun(1, func() {
		got, _ = Scan(context.Background(), snap, goLang, last-windowLines, last)
	})
	if allocs > maxWindowAllocs {
		t.Fatalf("Scan of %d lines in a %d-line file made %.0f allocations, want at most %d", windowLines, last+1, allocs, maxWindowAllocs)
	}
	if len(got) == 0 || got[0].Offset < snap.LineStart(last-windowLines) {
		t.Fatalf("Scan returned brackets outside the window: %v", got[:min(len(got), 1)])
	}
}

func TestScanWithoutLanguage(t *testing.T) {
	if got, err := Scan(context.Background(), chunkedText("(a)"), nil, 0, 0); got != nil || err != nil {
		t.Fatalf("Scan without language = %v, %v", got, err)
	}
	if Supports(nil) || !Supports(editor.LanguageNamed("Go")) {
		t.Fatal("Supports gave a wrong result")
	}
}

func TestScanStopsWhenCanceled(t *testing.T) {
	ctx, cancel := context.WithCancel(context.Background())
	cancel()
	if _, err := Scan(ctx, chunkedText("()"), editor.LanguageNamed("Go"), 0, 0); err == nil {
		t.Fatal("Scan ignored a canceled context")
	}
}
