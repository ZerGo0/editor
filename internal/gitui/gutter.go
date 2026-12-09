package gitui

import (
	"errors"
	"fmt"
	"os"
	"path/filepath"

	"github.com/ZerGo0/editor/internal/applog"
	"github.com/ZerGo0/editor/internal/git"
	"github.com/egoist/mygo/ui"
	"github.com/egoist/mygo/ui/editor"
)

const (
	maxBases      = 64
	indexFileName = "index"
)

type baseEntry struct {
	key     string
	buf     *editor.Buffer
	loading bool
	missing bool
}

type untrackedCache struct {
	status     *git.Status
	set        map[string]bool
	conflicted map[string]bool
	staged     map[string]bool
	index      string
}

func (g *Git) statusFacts() *untrackedCache {
	st := g.status()
	if g.untracked.status != st {
		set, conflicted, staged := map[string]bool{}, map[string]bool{}, map[string]bool{}
		for _, f := range st.Staged() {
			staged[f.Path] = true
		}
		for _, f := range st.Files {
			switch {
			case f.Conflict:
				conflicted[f.Path] = true
			case f.Index == codeUntracked:
				set[f.Path] = true
			}
		}
		g.untracked = untrackedCache{status: st, set: set, conflicted: conflicted, staged: staged, index: indexStamp(g.repo.MetaDir())}
	}
	return &g.untracked
}

func indexStamp(gitDir string) string {
	info, err := os.Stat(filepath.Join(gitDir, indexFileName))
	if err != nil {
		return ""
	}
	return fmt.Sprintf("%d:%d", info.ModTime().UnixNano(), info.Size())
}

func evictOne[V any](m map[string]V, limit int) {
	if len(m) < limit {
		return
	}
	for k := range m {
		delete(m, k)
		return
	}
}

func (g *Git) isUntracked(rel string) bool {
	if g.status() == nil {
		return false
	}
	return g.statusFacts().set[rel]
}

func (g *Git) Base(path string) *editor.Buffer {
	g.baseRev.Get()
	g.phase.Get()
	g.snap.Get()
	return g.PeekBase(path)
}

func (g *Git) PeekBase(path string) *editor.Buffer {
	return ui.Untrack(func() *editor.Buffer { return g.loadBase(path) })
}

func (g *Git) loadBase(path string) *editor.Buffer {
	if !g.ready() || g.status() == nil {
		return nil
	}
	rel, ok := g.paths.rel(path)
	if !ok {
		return nil
	}
	facts := g.statusFacts()
	if facts.set[rel] || facts.conflicted[rel] {
		return nil
	}
	key := g.status().OID + ":" + facts.index
	prev, ok := g.bases[rel]
	if ok && prev.key == key {
		return prev.buf
	}
	if !ok {
		evictOne(g.bases, maxBases)
	}
	e := &baseEntry{key: key, loading: true}
	if ok {
		e.buf = prev.buf
	}
	g.bases[rel] = e
	r := g.repo
	applog.Go(func() {
		data, err := r.Show(g.ctx, indexRev, rel)
		if err == nil {
			err = checkText(data)
		}
		g.post(func() {
			if g.bases[rel] != e {
				return
			}
			defer g.baseRev.Set(g.baseRev.Peek() + 1)
			e.loading = false
			if err != nil {
				e.buf = nil
				e.missing = errors.Is(err, git.ErrNotFound) || errors.Is(err, errBinary) || errors.Is(err, errTooLarge)
				if !e.missing {
					delete(g.bases, rel)
				}
				return
			}
			text := string(data)
			if e.buf != nil && e.buf.String() == text {
				return
			}
			buf := editor.NewBuffer(text)
			buf.SetLanguage(g.h.Language(path, text))
			e.buf = buf
		})
	})
	return e.buf
}
