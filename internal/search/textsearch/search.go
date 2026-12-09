package textsearch

import (
	"bytes"
	"context"
	"errors"
	"fmt"
	"io"
	"os"
	"path/filepath"
	"runtime"
	"sort"
	"strings"
	"sync"
	"sync/atomic"
	"unsafe"

	"github.com/ZerGo0/editor/internal/applog"
	"github.com/ZerGo0/editor/internal/telemetry"
	"go.opentelemetry.io/otel/attribute"
)

const (
	DefaultMaxFileSize int64 = 10 << 20
	DefaultLimit             = 2000
	binarySniffBytes         = 8000
	maxDefaultWorkers        = 4
	maxKeptBufferBytes       = 256 << 10
)

type FileResult struct {
	Path    string
	Matches []Match
}

type Stats struct {
	Files     int
	Matched   int
	Skipped   int
	Truncated bool
}

type Options struct {
	Root        string
	Files       []string
	Rels        []string
	Overlay     func(path string) (text string, ok bool)
	MaxFileSize int64
	Limit       int
	Workers     int
}

func SortResults(rs []FileResult) {
	sort.Slice(rs, func(i, j int) bool { return rs[i].Path < rs[j].Path })
}

func Search(ctx context.Context, m *Matcher, o Options, emit func(FileResult)) (Stats, error) {
	if m == nil {
		return Stats{}, fmt.Errorf("textsearch: nil matcher")
	}
	o = o.withDefaults()
	ctx, span := telemetry.Start(ctx, telemetry.SpanTextSearch)
	defer span.End()
	runCtx, cancel := context.WithCancel(ctx)
	defer cancel()

	results, counts := startScan(runCtx, m, o)
	var st Stats
	total := 0
	for r := range results {
		if st.Truncated {
			continue
		}
		if room := o.Limit - total; len(r.Matches) > room {
			r.Matches = r.Matches[:room]
			st.Truncated = true
			cancel()
		}
		if len(r.Matches) == 0 {
			continue
		}
		total += len(r.Matches)
		st.Matched++
		emit(r)
	}
	st.Files = int(counts.scanned.Load())
	st.Skipped = int(counts.skipped.Load())
	span.SetAttributes(attribute.Int("files", st.Files), attribute.Int("matched", st.Matched), attribute.Bool("truncated", st.Truncated))
	return st, ctx.Err()
}

func (o Options) withDefaults() Options {
	if o.MaxFileSize <= 0 {
		o.MaxFileSize = DefaultMaxFileSize
	}
	if o.Limit <= 0 {
		o.Limit = DefaultLimit
	}
	if o.Workers <= 0 {
		o.Workers = max(1, min(runtime.GOMAXPROCS(0)-1, maxDefaultWorkers))
	}
	return o
}

type scanCounts struct {
	scanned, skipped atomic.Int64
}

func startScan(runCtx context.Context, m *Matcher, o Options) (<-chan FileResult, *scanCounts) {
	results := make(chan FileResult)
	counts := &scanCounts{}
	var next atomic.Int64
	total := int64(o.count())

	var wg sync.WaitGroup
	for range o.Workers {
		wg.Add(1)
		applog.Go(func() {
			defer wg.Done()
			var buf []byte
			for {
				i := int(next.Add(1) - 1)
				if int64(i) >= total || runCtx.Err() != nil {
					return
				}
				rel := o.rel(i)
				if !m.Wants(rel) {
					continue
				}
				p := o.abs(i, rel)
				text, ok := loadText(p, o, &buf)
				if !ok {
					counts.skipped.Add(1)
					continue
				}
				counts.scanned.Add(1)
				matches := scanText(runCtx, m, text, o.Limit+1)
				if len(matches) == 0 {
					continue
				}
				select {
				case results <- FileResult{Path: p, Matches: matches}:
				case <-runCtx.Done():
					return
				}
			}
		})
	}
	applog.Go(func() {
		wg.Wait()
		close(results)
	})
	return results, counts
}

func (o Options) count() int {
	if o.Rels != nil {
		return len(o.Rels)
	}
	return len(o.Files)
}

func (o Options) rel(i int) string {
	if o.Rels != nil {
		return o.Rels[i]
	}
	return relPath(o.Root, o.Files[i])
}

func (o Options) abs(i int, rel string) string {
	if o.Rels != nil {
		return o.Root + string(filepath.Separator) + filepath.FromSlash(rel)
	}
	return o.Files[i]
}

func relPath(root, p string) string {
	if root != "" {
		if rel, err := filepath.Rel(root, p); err == nil {
			return filepath.ToSlash(rel)
		}
	}
	return filepath.ToSlash(p)
}

func loadText(p string, o Options, buf *[]byte) (string, bool) {
	if o.Overlay != nil {
		if text, ok := o.Overlay(p); ok {
			return text, true
		}
	}
	data, err := readContent(p, o.MaxFileSize, *buf)
	if err != nil {
		return "", false
	}
	if cap(data) <= maxKeptBufferBytes {
		*buf = data[:0]
	} else {
		*buf = nil
	}
	// SAFETY: the buffer stays unchanged until the worker loads the next file, and every Match copies the text it keeps.
	return unsafe.String(unsafe.SliceData(data), len(data)), true
}

func readText(p string, maxSize int64) (string, os.FileInfo, error) {
	data, info, err := readFile(p, maxSize, nil)
	if err != nil {
		return "", nil, err
	}
	return string(data), info, nil
}

func readFile(p string, maxSize int64, buf []byte) ([]byte, os.FileInfo, error) {
	f, err := os.Open(p)
	if err != nil {
		return nil, nil, err
	}
	defer f.Close()
	info, err := f.Stat()
	if err != nil {
		return nil, nil, err
	}
	if !info.Mode().IsRegular() || info.Size() > maxSize {
		return nil, nil, fmt.Errorf("textsearch: %s is not a regular file within %d bytes", p, maxSize)
	}
	data, err := readInto(f, p, buf, int(info.Size()))
	return data, info, err
}

func readInto[R io.Reader](r R, p string, buf []byte, size int) ([]byte, error) {
	if cap(buf) < size {
		buf = make([]byte, size)
	}
	buf = buf[:size]
	sniff := min(size, binarySniffBytes)
	n, err := io.ReadFull(r, buf[:sniff])
	if bytes.IndexByte(buf[:n], 0) >= 0 {
		return nil, fmt.Errorf("textsearch: %s is a binary file", p)
	}
	if err == nil {
		var rest int
		rest, err = io.ReadFull(r, buf[sniff:])
		n += rest
	}
	if err != nil && !errors.Is(err, io.ErrUnexpectedEOF) && !errors.Is(err, io.EOF) {
		return nil, err
	}
	return buf[:n], nil
}

func scanText(ctx context.Context, m *Matcher, text string, limit int) []Match {
	if m.multiline && strings.Contains(text, "\r\n") {
		text = strings.ReplaceAll(text, "\r\n", "\n")
	}
	var out []Match
	var rc runeCounter
	m.each(ctx, text, limit, func(h hit) bool {
		out = append(out, buildMatch(text, h, &rc))
		return len(out) < limit
	})
	return out
}
