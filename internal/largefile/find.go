package largefile

import (
	"context"
	"encoding/binary"
	"errors"
	"fmt"
	"io"
)

const (
	findChunk  = 1 << 18
	maxPattern = 4096
	asciiCase  = 'a' - 'A'

	wordBytes      = 8
	asciiCaseShift = 2
	highBits       = 0x8080808080808080
	lowSevenBits   = 0x7f7f7f7f7f7f7f7f
	aBias          = 0x0101010101010101 * (0x80 - 'A')
	zBias          = 0x0101010101010101 * (0x80 - 'Z' - 1)
)

func (d *Doc) Find(ctx context.Context, from int64, pattern string, matchCase, backward bool) (start, end int64, found bool, err error) {
	if pattern == "" {
		return 0, 0, false, nil
	}
	if len(pattern) > maxPattern {
		return 0, 0, false, fmt.Errorf("find: pattern is longer than %d bytes", maxPattern)
	}
	d.mu.Lock()
	snap := d.snapshotLocked()
	closed := d.closed
	d.mu.Unlock()
	if closed {
		return 0, 0, false, errClosed
	}
	pat := []byte(pattern)
	fold := !matchCase
	if fold {
		lowerASCII(pat)
	}
	lo, hi := snap.starts(from, int64(len(pat)), backward)
	at, found, err := snap.scan(ctx, lo, hi, pat, fold, backward)
	if err != nil || !found {
		return 0, 0, false, err
	}
	return at, at + int64(len(pat)), true, nil
}

func (s snapshot) window(ctx context.Context, buf []byte, lo, hi int64, fold bool) ([]byte, error) {
	if err := ctx.Err(); err != nil {
		return nil, err
	}
	w := buf[:hi-lo]
	n, err := s.readAt(w, lo)
	if err != nil && !errors.Is(err, io.EOF) {
		return nil, fmt.Errorf("find: %w", err)
	}
	w = w[:n]
	if fold {
		lowerASCII(w)
	}
	return w, nil
}

// TECHDEBT: Ignoring case folds ASCII letters only; fold Unicode with a rune-aware matcher if users need it.
func lowerASCII(b []byte) {
	i := 0
	for ; i+wordBytes <= len(b); i += wordBytes {
		v := binary.LittleEndian.Uint64(b[i:])
		low := v & lowSevenBits
		atLeastA := low + aBias
		pastZ := low + zBias
		upper := ^v & (atLeastA ^ pastZ) & highBits
		binary.LittleEndian.PutUint64(b[i:], v|upper>>asciiCaseShift)
	}
	for ; i < len(b); i++ {
		if c := b[i]; 'A' <= c && c <= 'Z' {
			b[i] = c + asciiCase
		}
	}
}
