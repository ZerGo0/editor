package largefile

import (
	"bytes"
	"context"
	"errors"
	"math/rand/v2"
	"strings"
	"sync/atomic"
	"testing"
)

const scanChunks = 6

func scanData(chunks int) []byte {
	return bytes.Repeat([]byte("filler line\n"), chunks*findChunk/len("filler line\n"))
}

func findAll(t *testing.T, d *Doc, from int64, pattern string, matchCase, backward bool) (int64, bool) {
	t.Helper()
	start, end, found, err := d.Find(context.Background(), from, pattern, matchCase, backward)
	if err != nil {
		t.Fatal(err)
	}
	if found && end-start != int64(len(pattern)) {
		t.Fatalf("match %d..%d has the wrong length", start, end)
	}
	return start, found
}

func TestFindChunkEdgesFollowTheStart(t *testing.T) {
	const from = 123
	data := scanData(scanChunks)
	for _, edge := range []int{findChunk, 2 * findChunk, 4 * findChunk} {
		for _, shift := range []int{-len(needle), -len(needle) + 1, -1, 0, 1} {
			at := from + edge + shift
			clean := bytes.Clone(data)
			copy(clean[at:], needle)
			d := openTemp(t, clean)
			if got, ok := findAll(t, d, from, needle, true, false); !ok || got != int64(at) {
				t.Fatalf("forward edge %d shift %d: %d, %v; want %d", edge, shift, got, ok, at)
			}
			if got, ok := findAll(t, d, int64(at+len(needle)), needle, true, true); !ok || got != int64(at) {
				t.Fatalf("backward edge %d shift %d: %d, %v; want %d", edge, shift, got, ok, at)
			}
		}
	}
}

func TestFindFirstMatchInSearchOrderWins(t *testing.T) {
	data := scanData(scanChunks)
	early, mid, late := 1*findChunk+10, 3*findChunk+10, 5*findChunk+10
	for _, p := range []int{early, mid, late} {
		copy(data[p:], needle)
	}
	d := openTemp(t, data)
	if got, ok := findAll(t, d, 0, needle, true, false); !ok || got != int64(early) {
		t.Fatalf("forward = %d, %v; want %d", got, ok, early)
	}
	if got, ok := findAll(t, d, int64(early+1), needle, true, false); !ok || got != int64(mid) {
		t.Fatalf("forward after the first = %d, %v; want %d", got, ok, mid)
	}
	if got, ok := findAll(t, d, d.Len(), needle, true, true); !ok || got != int64(late) {
		t.Fatalf("backward = %d, %v; want %d", got, ok, late)
	}
	if got, ok := findAll(t, d, int64(late), needle, true, true); !ok || got != int64(mid) {
		t.Fatalf("backward before the last = %d, %v; want %d", got, ok, mid)
	}
}

func TestFindMissesAreNotFound(t *testing.T) {
	d := openTemp(t, scanData(scanChunks))
	if _, ok := findAll(t, d, 0, needle, true, false); ok {
		t.Fatal("forward found a pattern that is not there")
	}
	if _, ok := findAll(t, d, d.Len(), needle, true, true); ok {
		t.Fatal("backward found a pattern that is not there")
	}
	if _, ok := findAll(t, d, d.Len()+10, needle, true, false); ok {
		t.Fatal("forward from past the end found a match")
	}
	if _, ok := findAll(t, d, -10, needle, true, true); ok {
		t.Fatal("backward from before the start found a match")
	}
}

func TestFindFoldsCaseAcrossChunks(t *testing.T) {
	data := scanData(scanChunks)
	at := 2*findChunk - 4
	copy(data[at:], "nEEdlExyz")
	d := openTemp(t, data)
	if got, ok := findAll(t, d, 0, "NEEDLEXYZ", false, false); !ok || got != int64(at) {
		t.Fatalf("forward = %d, %v; want %d", got, ok, at)
	}
	if got, ok := findAll(t, d, d.Len(), "needlexyz", false, true); !ok || got != int64(at) {
		t.Fatalf("backward = %d, %v; want %d", got, ok, at)
	}
	if _, ok := findAll(t, d, 0, "NEEDLEXYZ", true, false); ok {
		t.Fatal("a case-sensitive find matched other letter case")
	}
}

func TestFindAgreesWithAPlainScan(t *testing.T) {
	rng := rand.New(rand.NewPCG(1, 2))
	data := make([]byte, 3*findChunk+777)
	for i := range data {
		data[i] = "abAB"[rng.IntN(4)]
	}
	d := openTemp(t, data)
	lower := strings.ToLower(string(data))
	for range 40 {
		m := 3 + rng.IntN(5)
		at := rng.IntN(len(data) - m)
		pattern := string(data[at : at+m])
		from := int64(rng.IntN(len(data) + 1))
		wantFwd := -1
		if i := strings.Index(lower[from:], strings.ToLower(pattern)); i >= 0 {
			wantFwd = int(from) + i
		}
		if got, ok := findAll(t, d, from, pattern, false, false); (wantFwd >= 0) != ok || (ok && got != int64(wantFwd)) {
			t.Fatalf("forward %q from %d = %d, %v; want %d", pattern, from, got, ok, wantFwd)
		}
		wantBack := -1
		if limit := min(int(from), len(data)-m+1); limit > 0 {
			wantBack = strings.LastIndex(lower[:limit+m-1], strings.ToLower(pattern))
		}
		if got, ok := findAll(t, d, from, pattern, false, true); (wantBack >= 0) != ok || (ok && got != int64(wantBack)) {
			t.Fatalf("backward %q from %d = %d, %v; want %d", pattern, from, got, ok, wantBack)
		}
	}
}

type countdownContext struct {
	context.Context
	left  atomic.Int64
	calls atomic.Int64
}

func (c *countdownContext) Err() error {
	c.calls.Add(1)
	if c.left.Add(-1) < 0 {
		return context.Canceled
	}
	return nil
}

func TestFindStopsWhenCanceledMidScan(t *testing.T) {
	d := openTemp(t, scanData(scanChunks))
	for _, backward := range []bool{false, true} {
		ctx := &countdownContext{Context: context.Background()}
		ctx.left.Store(2)
		from := int64(0)
		if backward {
			from = d.Len()
		}
		if _, _, found, err := d.Find(ctx, from, needle, true, backward); found || !errors.Is(err, context.Canceled) {
			t.Fatalf("backward=%v: found=%v err=%v; want Canceled", backward, found, err)
		}
		if calls := ctx.calls.Load(); calls >= scanChunks*2 {
			t.Fatalf("backward=%v: %d context checks, the scan did not stop early", backward, calls)
		}
	}
}
