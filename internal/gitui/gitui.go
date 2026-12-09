package gitui

import (
	"context"
	"errors"
	"sync"
	"time"

	"github.com/ZerGo0/editor/internal/applog"
	"github.com/ZerGo0/editor/internal/git"
	"github.com/ZerGo0/editor/internal/multidiff"
	"github.com/egoist/mygo/ui"
)

type phase int

const (
	phaseLoading phase = iota
	phaseNoGit
	phaseNoRepo
	phaseError
	phaseReady
)

type Git struct {
	h      Host
	deps   deps
	ctx    context.Context
	cancel context.CancelFunc
	closed bool

	phase   *ui.Signal[phase]
	openErr *ui.Signal[error]
	repo    repo
	paths   pathMap

	snap    *ui.Signal[snapshot]
	columns *ui.Signal[logWidths]
	refresh refresher

	writeMu sync.Mutex
	busy    *ui.Signal[string]
	tasks   *ui.Signal[[]*task]

	commit     commitState
	changes    changesState
	viewed     *multidiff.Memory
	graph      graphState
	log        *logState
	branches   branchesState
	push       pushState
	picker     quickPickState
	shelf      shelfState
	rebase     rebaseState
	conflicts  conflictsState
	worktrees  worktreeState
	submodules submoduleState
	remotes    remotesState
	change     changeState
	caret      caretBlame
	baseRev    *ui.Signal[int]

	bases      map[string]*baseEntry
	untracked  untrackedCache
	blames     map[string]*blameState
	blameOpts  blameOptions
	diffOpts   diffOptions
	layout     viewLayout
	tabs       map[string]*diffTab
	tabOrder   []string
	patchTabs  map[string]*patchTab
	patchOrder []string
	reviews    []*patchTab
	histories  map[string]*logState
	mergeTools map[string]*mergeTool
	clipboard  *ui.Signal[string]
	wantsPanel bool

	settings   *ui.Signal[Settings]
	autoFetch  *time.Timer
	template   *ui.Signal[func() string]
	headHook   func()
	statusHook func([]git.FileStatus)
	toggleWrap func()
}

func New(h Host) *Git {
	return newGit(h, defaultDeps())
}

func newGit(h Host, d deps) *Git {
	ctx, cancel := context.WithCancel(context.Background())
	g := &Git{
		h: h, deps: d, ctx: ctx, cancel: cancel,
		phase:      ui.NewSignal(phaseLoading),
		openErr:    ui.NewSignalFunc[error](nil, nil),
		snap:       ui.NewSignalFunc(snapshot{}, nil),
		columns:    ui.NewSignal(logWidths{}),
		busy:       ui.NewSignal(""),
		tasks:      ui.NewSignalFunc[[]*task](nil, nil),
		clipboard:  ui.NewSignal(""),
		settings:   ui.NewSignal(DefaultSettings()),
		template:   ui.NewSignalFunc[func() string](nil, nil),
		bases:      map[string]*baseEntry{},
		blames:     map[string]*blameState{},
		tabs:       map[string]*diffTab{},
		patchTabs:  map[string]*patchTab{},
		histories:  map[string]*logState{},
		mergeTools: map[string]*mergeTool{},
	}
	g.initViews()
	g.open()
	return g
}

func (g *Git) initViews() {
	g.commit = newCommitState()
	g.changes = newChangesState(g.changeEntries)
	g.graph = newGraphState()
	g.branches = newBranchesState()
	g.picker = newQuickPickState()
	g.push = newPushState()
	g.shelf = newShelfState()
	g.worktrees = newWorktreeState()
	g.submodules = newSubmoduleState()
	g.remotes = newRemotesState()
	g.log = newLogState(g, "")
	g.initDiffViews()
	g.restoreState()
	g.registerRestorers()
}

func (g *Git) open() {
	g.openErr.Set(nil)
	g.phase.Set(phaseLoading)
	root, data := g.h.RootDir(), g.h.UserDataDir()
	applog.Go(func() {
		if !g.deps.available() {
			g.post(func() { g.phase.Set(phaseNoGit) })
			return
		}
		r, err := g.deps.open(g.ctx, root, data)
		g.post(func() {
			switch {
			case errors.Is(err, git.ErrNotRepo):
				g.phase.Set(phaseNoRepo)
			case errors.Is(err, git.ErrUnavailable):
				g.phase.Set(phaseNoGit)
			case err != nil:
				g.openErr.Set(err)
				g.phase.Set(phaseError)
			default:
				g.setRepo(r)
			}
		})
	})
}

func (g *Git) setRepo(r repo) {
	g.repo = r
	g.paths = newPathMap(g.h.RootDir(), r.WorkDir())
	g.phase.Set(phaseReady)
	g.refreshNow()
	g.scheduleAutoFetch()
	applog.Go(func() {
		g.deps.watch(g.ctx, r.MetaDir(), func() { g.post(g.scheduleRefresh) })
		g.post(func() { g.refresh.unwatched = true })
	})
}

func (g *Git) Close() {
	if g.closed {
		return
	}
	g.closed = true
	g.cancel()
	g.refresh.stop()
	if g.autoFetch != nil {
		g.autoFetch.Stop()
	}
	g.log.stopTimer()
	for _, s := range g.histories {
		s.stopTimer()
	}
	for _, t := range g.tabs {
		t.close()
	}
	for _, t := range g.patchTabs {
		t.view.Close()
	}
}

func (g *Git) post(fn func()) {
	g.h.Update(func() {
		if !g.closed {
			fn()
		}
	})
}

func (g *Git) ready() bool {
	return g.phase.Get() == phaseReady && g.repo != nil
}

func (g *Git) Ready() bool {
	return g.ready()
}

func (g *Git) ChangeCount() int {
	st := g.status()
	if st == nil {
		return 0
	}
	n := 0
	for _, f := range st.Files {
		if f.Index != statusIgnored {
			n++
		}
	}
	return n
}

func (g *Git) WantsPanel() bool {
	want := g.wantsPanel
	g.wantsPanel = false
	return want
}

func (g *Git) initRepository() {
	if g.phase.Peek() == phaseReady {
		return
	}
	root := g.h.RootDir()
	g.phase.Set(phaseLoading)
	branch := g.settings.Peek().DefaultBranchName
	applog.Go(func() {
		err := g.deps.initRepo(g.ctx, root, branch)
		g.post(func() {
			if err != nil {
				g.openErr.Set(err)
				g.phase.Set(phaseError)
				g.h.ShowError("Cannot initialize the repository", err)
				return
			}
			g.open()
		})
	})
}
