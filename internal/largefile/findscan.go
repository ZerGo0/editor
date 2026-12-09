package largefile

import (
	"bytes"
	"context"
	"runtime"
	"sync"
	"sync/atomic"

	"github.com/ZerGo0/editor/internal/applog"
)

const findWorkerBytes = 64 << 20

func (s snapshot) starts(from, m int64, backward bool) (lo, hi int64) {
	last := s.t.len() - m + 1
	if backward {
		return 0, max(0, min(from, last))
	}
	return max(0, from), max(0, last)
}

func (s snapshot) scan(ctx context.Context, lo, hi int64, pat []byte, fold, backward bool) (int64, bool, error) {
	chunks := (hi - lo + findChunk - 1) / findChunk
	if chunks <= 0 {
		return 0, false, nil
	}
	sc := &scanner{ctx: ctx, snap: s, pat: pat, fold: fold, backward: backward, lo: lo, hi: hi}
	sc.limit.Store(chunks)
	sc.hit.chunk = chunks
	var wg sync.WaitGroup
	workers := min(int64(runtime.GOMAXPROCS(0)), chunks, max(1, (hi-lo)/findWorkerBytes))
	for range workers - 1 {
		wg.Add(1)
		applog.Go(func() {
			defer wg.Done()
			sc.work()
		})
	}
	sc.work()
	wg.Wait()
	return sc.hit.at, sc.hit.found, sc.hit.err
}

type scanHit struct {
	chunk int64
	at    int64
	found bool
	err   error
}

type scanner struct {
	ctx      context.Context
	snap     snapshot
	pat      []byte
	fold     bool
	backward bool
	lo, hi   int64

	next  atomic.Int64
	limit atomic.Int64
	mu    sync.Mutex
	hit   scanHit
}

func (sc *scanner) work() {
	var buf []byte
	for {
		k := sc.next.Add(1) - 1
		if k >= sc.limit.Load() {
			return
		}
		if buf == nil {
			buf = make([]byte, min(findChunk, sc.hi-sc.lo)+int64(len(sc.pat))-1)
		}
		at, found, err := sc.chunk(k, buf)
		if found || err != nil {
			sc.report(scanHit{chunk: k, at: at, found: found, err: err})
		}
	}
}

func (sc *scanner) report(h scanHit) {
	sc.mu.Lock()
	defer sc.mu.Unlock()
	if h.chunk < sc.hit.chunk {
		sc.hit = h
		sc.limit.Store(h.chunk)
	}
}

func (sc *scanner) chunk(k int64, buf []byte) (int64, bool, error) {
	var lo, hi int64
	if sc.backward {
		hi = sc.hi - k*findChunk
		lo = max(sc.lo, hi-findChunk)
	} else {
		lo = sc.lo + k*findChunk
		hi = min(sc.hi, lo+findChunk)
	}
	w, err := sc.snap.window(sc.ctx, buf, lo, hi+int64(len(sc.pat))-1, sc.fold)
	if err != nil {
		return 0, false, err
	}
	var i int
	if sc.backward {
		i = bytes.LastIndex(w, sc.pat)
	} else {
		i = bytes.Index(w, sc.pat)
	}
	if i < 0 {
		return 0, false, nil
	}
	return lo + int64(i), true, nil
}
