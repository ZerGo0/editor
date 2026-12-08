package gitui

import (
	"context"
	"maps"
	"path"

	"github.com/ZerGo0/editor/internal/design/action"
	"github.com/ZerGo0/editor/internal/design/feedback"
	"github.com/ZerGo0/editor/internal/design/list"
	"github.com/ZerGo0/editor/internal/design/pane"
	"github.com/ZerGo0/editor/internal/design/token"
	"github.com/ZerGo0/editor/internal/git"
	"github.com/ZerGo0/editor/internal/icons"
	"github.com/egoist/mygo/style"
	"github.com/egoist/mygo/ui"
)

const (
	paneChanges       = "changes"
	paneGraph         = "graph"
	changesPaneWeight = 2
	graphPaneWeight   = 1
)

type changesState struct {
	cursor  *ui.Signal[string]
	sel     *ui.Set[string]
	closed  *ui.Signal[map[string]bool]
	tree    *ui.Signal[bool]
	sort    *ui.Signal[sortKey]
	stack   pane.StackState
	entries func() []changeEntry
	input   entriesInput
	built   []changeEntry
}

type entriesInput struct {
	status *git.Status
	tree   bool
	sort   sortKey
	closed map[string]bool
}

func (a entriesInput) same(b entriesInput) bool {
	return a.status == b.status && a.tree == b.tree && a.sort == b.sort && maps.Equal(a.closed, b.closed)
}

type changesKind int

const (
	changesFailed changesKind = iota
	changesLoading
	changesShown
)

func newChangesState(entries func() []changeEntry) changesState {
	s := changesState{
		cursor:  ui.NewSignal(""),
		sel:     ui.NewSet[string](),
		closed:  ui.NewSignalFunc(map[string]bool{}, maps.Equal[map[string]bool]),
		tree:    ui.NewSignal(false),
		sort:    ui.NewSignal(sortPath),
		stack:   pane.NewStackState(),
		entries: entries,
	}
	s.stack.Weights.Set(map[string]float32{paneChanges: changesPaneWeight, paneGraph: graphPaneWeight})
	return s
}

func (g *Git) changeEntries() []changeEntry {
	s := &g.changes
	in := entriesInput{status: g.status(), tree: s.tree.Get(), sort: s.sort.Get(), closed: s.closed.Get()}
	if s.built != nil && s.input.same(in) {
		return s.built
	}
	s.input, s.built = in, flattenChanges(changeGroups(in.status), in.tree, in.sort, in.closed)
	return s.built
}

func (s *changesState) current() []changeEntry {
	return s.entries()
}

func (s *changesState) cursorEntry() (changeEntry, bool) {
	key := s.cursor.Peek()
	if key == "" {
		return changeEntry{}, false
	}
	for _, e := range s.entries() {
		if e.key == key {
			return e, true
		}
	}
	return changeEntry{}, false
}

func (s *changesState) toggle(key string) {
	s.setOpen(key, s.closed.Peek()[key])
}

func (s *changesState) setOpen(key string, open bool) {
	closed := s.closed.Peek()
	if closed[key] == !open {
		return
	}
	next := maps.Clone(closed)
	if next == nil {
		next = map[string]bool{}
	}
	next[key] = !open
	s.closed.Set(next)
}

func (s *changesState) setTree(on bool) {
	s.tree.Set(on)
}

func (s *changesState) setSort(key sortKey) {
	s.sort.Set(key)
}

func (s *changesState) collapseGroup(gr group) {
	for _, e := range s.entries() {
		if e.group == gr && e.kind == entryDir {
			s.setOpen(e.key, false)
		}
	}
}

func (g *Git) SideView() {
	ui.Column().Style(style.Width(style.Fill), style.Height(style.Fill)).Children(func() {
		g.taskBars()
		g.gate(g.scmView)
	})
}

func (g *Git) gate(ready func()) {
	ui.DynamicOn(g.phase.Get, func(p phase) {
		switch {
		case p == phaseLoading:
			g.changesSkeleton("Loading repository")
		case p == phaseReady:
			if g.repo != nil {
				ready()
			}
		default:
			g.unavailableState(p)
		}
	})
}

func (g *Git) unavailableState(p phase) {
	switch p {
	case phaseNoGit:
		feedback.Empty(feedback.EmptyOptions{
			Title:    "Git is not installed",
			Message:  "Install Git or the Xcode Command Line Tools (xcode-select --install), then check again.",
			Action:   "Check Again",
			OnAction: g.open,
		})
	case phaseNoRepo:
		feedback.Empty(feedback.EmptyOptions{
			Title:    "This folder is not a Git repository",
			Message:  "Initialize a repository to track changes, or open a folder that has one.",
			Action:   "Initialize Repository",
			OnAction: g.initRepository,
		})
	case phaseError:
		errorState("Cannot open the repository", g.openErr.Peek(), g.open)
	}
}

func (g *Git) unavailable() bool {
	return g.phase.Get() != phaseLoading && !g.ready()
}

func taskKey(t *task) *task { return t }

func (g *Git) tasksWhere(keep func(*task) bool) func() []*task {
	return func() []*task {
		var out []*task
		for _, t := range g.tasks.Get() {
			if keep(t) {
				out = append(out, t)
			}
		}
		return out
	}
}

func (g *Git) taskBars() {
	keys := ""
	if info, ok := action.Lookup(cancelCommand); ok {
		keys = info.Keys
	}
	ui.For(g.tasksWhere(func(t *task) bool { return t.cancelable }), taskKey, func(t *task) {
		feedback.Task(t.label, feedback.TaskOptions{Value: t.fraction, Cancel: t.cancelLabel(), Keys: keys, OnCancel: t.cancel})
	})
}

func (g *Git) scmView() {
	ui.For(g.tasksWhere(func(t *task) bool { return !t.cancelable }), taskKey, func(t *task) {
		bar := feedback.Progress(t.label, t.fraction).Style(style.Position(style.Absolute), style.Top(token.Space0.Px()), style.Left(token.Space0.Px()), style.Right(token.Space0.Px()),
			style.ZIndex(token.LayerSticky.Z()))
		action.Tooltip(bar, t.label)
	})
	g.operationBanner()
	ui.Column().Style(style.Width(style.Fill), style.Grow(1), style.MinHeight(0)).Children(func() {
		pane.Stack(&g.changes.stack, []pane.Pane{
			{ID: paneChanges, Title: "Changes", Body: g.changesPane},
			{ID: paneGraph, Title: "Graph", Actions: g.graphActions, Busy: g.graph.loading.Get, Body: g.graphPane},
		})
	})
}

func (g *Git) changesKind() changesKind {
	snap := g.snap.Get()
	switch {
	case snap.status == nil && snap.err != nil:
		return changesFailed
	case snap.status == nil:
		return changesLoading
	}
	return changesShown
}

func (g *Git) changesPane() {
	ui.DynamicOn(g.changesKind, func(k changesKind) {
		switch k {
		case changesFailed:
			errorState("Cannot read the status", g.snap.Peek().err, g.refreshNow)
		case changesLoading:
			g.changesSkeleton("Loading changes")
		default:
			g.changesContent()
		}
	})
}

func (g *Git) changesContent() {
	g.commitBox()
	ui.Show(func() bool { return g.snap.Get().err != nil }, func() {
		errorText(func() string {
			if err := g.snap.Get().err; err != nil {
				return describe(err).Error()
			}
			return ""
		}).Style(style.Padding(token.Space0.Px(), token.PadView.Px()))
	})
	g.changesList()
}

func (g *Git) noChanges() bool {
	entries := g.changeEntries()
	return len(entries) == 1 && len(entries[0].rows) == 0
}

func changeEntryKey(e changeEntry) string { return e.key }

func (g *Git) changesList() {
	s := &g.changes
	ui.DynamicOn(g.noChanges, func(empty bool) {
		if empty {
			emptyState("No changes", "Edit files in this folder to see them here.")
			return
		}
		l := list.View(g.changeEntries, changeEntryKey, list.ViewOptions[changeEntry, string]{
			Label: "Changes", Tree: true, Select: s.cursor, SelectMany: s.sel,
		}, g.changeItem)
		l.OnKey(g.changeKey)
	})
}

func (g *Git) changeKey(k ui.KeyEvent) bool {
	s := &g.changes
	e, ok := s.cursorEntry()
	if !ok {
		return false
	}
	file := e.kind == entryFile
	switch {
	case file && keyIs(k, 0, ui.KeyEnter):
		g.openRowDiffWith(e.rows[0], false, true)
	case keyIs(k, 0, ui.KeyEnter):
		s.toggle(e.key)
	case !file && keyIs(k, 0, ui.KeyLeft):
		s.setOpen(e.key, false)
	case !file && keyIs(k, 0, ui.KeyRight):
		s.setOpen(e.key, true)
	case file && keyIs(k, 0, jumpToSourceKey):
		g.jumpToSource(rowFilePaths(g.targets(e))...)
	case file && keyIs(k, showDiffMods, showDiffKey):
		g.openRowDiffWith(e.rows[0], false, true)
	default:
		return false
	}
	return true
}

func (g *Git) changeItem(e changeEntry) list.Item {
	s := &g.changes
	it := list.Item{Label: e.label, Depth: e.depth, Menu: func(m *ui.Menu) { g.changeMenu(m, e) }}
	switch e.kind {
	case entryGroup:
		it.Branch, it.Open, it.Strong, it.Count = true, e.open, true, len(e.rows)
		it.Actions = func() { g.groupActions(e) }
		it.OnClick = func() { s.toggle(e.key) }
	case entryDir:
		it.Branch, it.Open, it.Tooltip = true, e.open, e.path
		it.Leading = func() { icons.FileIcon(path.Base(e.path), true, e.open, token.IconSize.Px()) }
		it.Actions = func() { g.rowActions(e) }
		it.OnClick = func() { s.toggle(e.key) }
	default:
		r := e.rows[0]
		code := r.code()
		it.Description, it.Git, it.Strike = e.path, gitStatus(code), code == codeDeleted
		it.Tooltip = statusText(r)
		it.Leading = func() { icons.FileIcon(e.label, false, false, token.IconSize.Px()) }
		it.Actions = func() { g.rowActions(e) }
		it.OnClick = func() { g.openRowDiffWith(r, true, false) }
		it.OnDoubleClick = func() { g.openRowDiffWith(r, false, true) }
	}
	return it
}

func (g *Git) targets(e changeEntry) []changeRow {
	s := &g.changes
	if s.sel.Has(e.key) && s.sel.Len() > 1 {
		return selectedRows(s.entries(), s.sel.Has)
	}
	return e.rows
}

func (g *Git) rowActions(e changeEntry) {
	ui.Dynamic(func() {
		cfg := g.settings.Get()
		if e.kind == entryFile && cfg.ShowInlineOpenFile {
			if cfg.OpenDiffOnClick {
				iconButton("Open File", icons.File, nil, func() { g.openFiles(g.targets(e)) })
			} else {
				iconButton("Open Changes", icons.Preview, nil, func() { g.openRowChanges(g.targets(e)) })
			}
		}
		switch e.group {
		case groupMerge:
			iconButton("Stage Changes", icons.Plus, g.isBusy, func() { g.stageRows(rowsIn(g.targets(e), groupMerge)) })
		case groupStaged:
			iconButton("Unstage Changes", icons.Minus, g.isBusy, func() { g.unstage(rowPaths(rowsIn(g.targets(e), groupStaged))...) })
		default:
			iconButton("Discard Changes", icons.Undo, g.isBusy, func() { g.rollback(rowsIn(g.targets(e), groupChanges)) })
			iconButton("Stage Changes", icons.Plus, g.isBusy, func() { g.stageRows(rowsIn(g.targets(e), groupChanges)) })
		}
	})
}

func (g *Git) groupActions(e changeEntry) {
	busy := func() bool { return g.isBusy() || len(e.rows) == 0 }
	empty := func() bool { return len(e.rows) == 0 }
	switch e.group {
	case groupMerge:
		iconButton("Resolve Conflicts...", icons.Merge, busy, g.openConflicts)
		iconButton("Stage All Merge Changes", icons.Plus, busy, func() { g.stageRows(e.rows) })
	case groupStaged:
		iconButton("Open Staged Changes", icons.Preview, empty, func() { g.openGroupChanges(groupStaged) })
		iconButton("Unstage All Changes", icons.Minus, busy, func() { g.unstage(rowPaths(e.rows)...) })
	default:
		iconButton("Open Changes", icons.Preview, empty, func() { g.openGroupChanges(groupChanges) })
		iconButton("Discard All Changes", icons.Undo, busy, func() { g.rollback(e.rows) })
		iconButton("Stage All Changes", icons.Plus, busy, func() { g.stageRows(e.rows) })
	}
}

func (g *Git) openGroupChanges(gr group) {
	g.openGroupAt(gr, "", false, true)
}

func (g *Git) stage(paths ...string) {
	if len(paths) == 0 {
		return
	}
	g.doSimple("Stage", func(ctx context.Context, r repo) error { return r.StageFiles(ctx, paths...) }, nil)
}

func (g *Git) unstage(paths ...string) {
	if len(paths) == 0 {
		return
	}
	g.doSimple("Unstage", func(ctx context.Context, r repo) error { return r.UnstageFiles(ctx, paths...) }, nil)
}
