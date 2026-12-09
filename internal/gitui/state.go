package gitui

import (
	"context"
	"os"
	"path"
	"path/filepath"
	"strings"
	"time"

	"github.com/ZerGo0/editor/internal/applog"
	"github.com/ZerGo0/editor/internal/git"
	"github.com/egoist/mygo"
)

const (
	refreshDelay   = 300 * time.Millisecond
	indexLockName  = "index.lock"
	lockRetryLimit = 10
	statusIgnored  = '!'
)

var ignoredGitDirs = map[string]bool{"objects": true, "logs": true, "hooks": true, "lfs": true}

type snapshot struct {
	status   *git.Status
	op       git.RepoState
	branches []git.Branch
	remotes  []git.Remote
	err      error
}

type refresher struct {
	timer     *time.Timer
	running   bool
	again     bool
	full      bool
	unwatched bool
	gen       int
	retries   int
}

func (r *refresher) stop() {
	if r.timer != nil {
		r.timer.Stop()
	}
}

func (g *Git) DiskChanged() {
	g.refresh.full = g.refresh.full || g.refresh.unwatched
	g.startRefreshTimer()
}

func (g *Git) scheduleRefresh() {
	g.refresh.full = true
	g.startRefreshTimer()
}

func (g *Git) startRefreshTimer() {
	if !g.ready() || g.closed {
		return
	}
	if g.refresh.timer != nil {
		g.refresh.timer.Reset(refreshDelay)
		return
	}
	g.refresh.timer = time.AfterFunc(refreshDelay, func() { g.post(g.refreshPending) })
}

func (g *Git) refreshNow() {
	g.refresh.full = true
	g.refreshPending()
}

func (g *Git) refreshPending() {
	if !g.ready() {
		return
	}
	if g.refresh.running {
		g.refresh.again = true
		return
	}
	prev := g.snap.Peek()
	full := g.refresh.full || prev.status == nil
	g.refresh.full = false
	g.refresh.running = true
	g.refresh.gen++
	gen, r := g.refresh.gen, g.repo
	force := g.refresh.retries >= lockRetryLimit
	applog.Go(func() {
		if !force && locked(r.MetaDir()) {
			g.post(func() {
				g.refresh.running = false
				g.refresh.retries++
				g.refresh.full = g.refresh.full || full
				g.startRefreshTimer()
			})
			return
		}
		snap := loadSnapshot(g.ctx, r, prev, full)
		g.post(func() {
			g.refresh.running, g.refresh.retries = false, 0
			if gen == g.refresh.gen {
				g.applySnapshot(snap)
			}
			if g.refresh.again {
				g.refresh.again = false
				g.refreshPending()
			}
		})
	})
}

func locked(gitDir string) bool {
	_, err := os.Stat(filepath.Join(gitDir, indexLockName))
	return err == nil
}

func loadSnapshot(ctx context.Context, r repo, prev snapshot, full bool) snapshot {
	st, err := r.Status(ctx)
	if err != nil {
		return snapshot{err: err}
	}
	if !full {
		return snapshot{status: st, op: prev.op, branches: prev.branches, remotes: prev.remotes}
	}
	op, err := r.State(ctx)
	if err != nil {
		return snapshot{err: err}
	}
	branches, err := r.Branches(ctx)
	if err != nil {
		return snapshot{err: err}
	}
	remotes, err := r.Remotes(ctx)
	if err != nil {
		return snapshot{err: err}
	}
	return snapshot{status: st, op: op, branches: branches, remotes: remotes}
}

func (g *Git) applySnapshot(s snapshot) {
	old := g.snap.Peek().status
	g.snap.Set(s)
	g.reblameChanged()
	g.reloadGroupTabs()
	g.reloadChangedDiffTabs(old, s.status)
	if g.statusHook != nil {
		var files []git.FileStatus
		if s.status != nil {
			files = s.status.Files
		}
		g.statusHook(files)
	}
	if s.status == nil || old == nil {
		return
	}
	switch {
	case old.OID != s.status.OID || old.Branch != s.status.Branch:
		g.headChanged()
	case old.Upstream != s.status.Upstream || old.Ahead != s.status.Ahead || old.Behind != s.status.Behind:
		if g.graph.started {
			g.reloadGraphQuietly()
		}
	}
}

func (g *Git) reloadGraphIfStarted() {
	if g.graph.started {
		g.reloadGraph()
	}
}

func (g *Git) headChanged() {
	if g.headHook != nil {
		g.headHook()
	}
	g.bases = map[string]*baseEntry{}
	g.caret.entries = map[string]*blameEntry{}
	g.reblameAll()
	if g.log.started {
		g.log.reload()
	}
	g.reloadGraphIfStarted()
}

func (g *Git) status() *git.Status { return g.snap.Get().status }

func (g *Git) opState() git.RepoState { return g.snap.Get().op }

func (g *Git) branchList() []git.Branch { return g.snap.Get().branches }

func (g *Git) remoteList() []git.Remote { return g.snap.Get().remotes }

func (g *Git) currentBranch() string {
	st := g.status()
	if st == nil {
		return ""
	}
	return st.Branch
}

func (g *Git) headLabel() string {
	st := g.status()
	switch {
	case st == nil:
		return ""
	case st.Detached:
		return shortHash(st.OID)
	case st.Branch == "":
		return "No branch"
	}
	return st.Branch
}

func watchDir(ctx context.Context, dir string, changed func()) {
	w, err := mygo.WatchFiles(ctx, dir, mygo.FileWatchOptions{
		Recursive: true,
		HintsOnly: true,
		Ignore: func(p string, isDir bool) bool {
			return isDir && ignoredGitDirs[firstSegment(p)]
		},
	})
	if err != nil {
		return
	}
	defer func() { _ = w.Close() }()
	for {
		if _, err := w.Next(ctx); err != nil {
			return
		}
		changed()
	}
}

func firstSegment(p string) string {
	p = path.Clean(p)
	first, _, _ := strings.Cut(p, "/")
	return first
}
