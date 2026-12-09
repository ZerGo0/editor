package files

import (
	"bytes"
	"context"
	"os"
	"path"
	"path/filepath"
	"slices"
	"sync"
	"time"

	"github.com/ZerGo0/editor/internal/syntax"
	"github.com/ZerGo0/editor/internal/telemetry"
	"github.com/egoist/mygo/ui/editor"
	"go.opentelemetry.io/otel/attribute"
)

const (
	maxScanFileSize = 1 << 20
	binarySniffSize = 8000
)

type Visitor interface {
	Update(path string, lang *editor.Language, text string)
	Remove(path string)
}

type Scanner struct {
	Root     string
	Visitors []Visitor
	MaxFiles int
	mu       sync.Mutex
	mtimes   map[string]time.Time
}

func (s *Scanner) Scan(ctx context.Context, rels []string) {
	s.mu.Lock()
	defer s.mu.Unlock()
	_, span := telemetry.Start(ctx, telemetry.SpanIndex, attribute.Int("files", len(rels)))
	defer span.End()
	rels = s.limit(rels)
	seen := make(map[string]bool, len(rels))
	for _, rel := range rels {
		if ctx.Err() != nil {
			return
		}
		if abs, ok := s.scanFile(rel); ok {
			seen[abs] = true
		}
	}
	for p := range s.mtimes {
		if !seen[p] {
			delete(s.mtimes, p)
			for _, v := range s.Visitors {
				v.Remove(p)
			}
		}
	}
}

func (s *Scanner) Rescan(ctx context.Context, rels, dirs []string) {
	s.mu.Lock()
	defer s.mu.Unlock()
	for _, rel := range s.limit(rels) {
		if ctx.Err() != nil {
			return
		}
		if slices.Contains(dirs, path.Dir(rel)) {
			s.scanFile(rel)
		}
	}
}

func (s *Scanner) limit(rels []string) []string {
	if s.MaxFiles > 0 && len(rels) > s.MaxFiles {
		return rels[:s.MaxFiles]
	}
	return rels
}

func (s *Scanner) scanFile(rel string) (abs string, ok bool) {
	lang := syntax.ForName(rel)
	if lang == nil {
		return "", false
	}
	if s.mtimes == nil {
		s.mtimes = map[string]time.Time{}
	}
	abs = filepath.Join(s.Root, filepath.FromSlash(rel))
	info, err := os.Stat(abs)
	if err != nil || info.Size() > maxScanFileSize || s.mtimes[abs].Equal(info.ModTime()) {
		return abs, true
	}
	data, err := os.ReadFile(abs)
	if err != nil || bytes.IndexByte(data[:min(len(data), binarySniffSize)], 0) >= 0 {
		return abs, true
	}
	text := string(data)
	for _, v := range s.Visitors {
		v.Update(abs, lang, text)
	}
	s.mtimes[abs] = info.ModTime()
	return abs, true
}
