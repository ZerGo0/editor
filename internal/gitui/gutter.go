package gitui

import (
	"errors"
	"fmt"
	"os"
	"path/filepath"

	"github.com/ZerGo0/editor/internal/applog"
	"github.com/ZerGo0/editor/internal/git"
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
	index      string
}

func (g *Git) statusFacts() *untrackedCache {
	st := g.snap.status
	if g.untracked.status != st {
		set, conflicted := map[string]bool{}, map[string]bool{}
		for _, f := range st.Files {
			switch {
			case f.Conflict:
				conflicted[f.Path] = true
			case f.Index == codeUntracked:
				set[f.Path] = true
			}
		}
		g.untracked = untrackedCache{status: st, set: set, conflicted: conflicted, index: indexStamp(g.repo.MetaDir())}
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

func (g *Git) isUntracked(rel string) bool {
	if g.snap.status == nil {
		return false
	}
	return g.statusFacts().set[rel]
}

func (g *Git) Base(path string) *editor.Buffer {
	if !g.ready() || g.snap.status == nil {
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
	key := g.snap.status.OID + ":" + facts.index
	prev, ok := g.bases[rel]
	if ok && prev.key == key {
		return prev.buf
	}
	if !ok && len(g.bases) >= maxBases {
		for k := range g.bases {
			delete(g.bases, k)
			break
		}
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
