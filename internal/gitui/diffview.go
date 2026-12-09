package gitui

import (
	"context"
	"errors"
	"fmt"

	"github.com/ZerGo0/editor/internal/applog"
	"github.com/ZerGo0/editor/internal/design"
	"github.com/ZerGo0/editor/internal/design/action"
	"github.com/ZerGo0/editor/internal/design/feedback"
	"github.com/ZerGo0/editor/internal/design/pane"
	"github.com/ZerGo0/editor/internal/findwidget"
	"github.com/ZerGo0/editor/internal/git"
	"github.com/ZerGo0/editor/internal/git/diffmode"
	"github.com/ZerGo0/editor/internal/icons"
	"github.com/ZerGo0/editor/internal/multidiff"
	"github.com/ZerGo0/editor/internal/viewer"
	s "github.com/egoist/mygo/style"
	"github.com/egoist/mygo/ui"
	"github.com/egoist/mygo/ui/editor"
)

const (
	maxKeptTabs      = 32
	readOnlyNote     = "Read only"
	moreActionsLabel = "More Actions..."
)

const (
	layoutSideBySide = iota
	layoutUnified
)

var layoutNames = []string{"Side by Side", "Unified"}

type diffShown struct {
	state  *editor.DiffState
	engine *diffmode.Engine
	media  *viewer.Compare
}

type diffBodyKey struct {
	err    error
	shown  diffShown
	texts  diffmode.Texts
	layout int
	wrap   bool
}

type diffTab struct {
	g         *Git
	src       diffSource
	state     *editor.DiffState
	engine    *diffmode.Engine
	live      bool
	liveBuf   *editor.Buffer
	media     *viewer.Compare
	layout    *ui.Signal[int]
	loading   *ui.Signal[bool]
	err       *ui.Signal[error]
	shown     *ui.Signal[diffShown]
	caret     *ui.Signal[int]
	gen       int
	bar       diffBar
	ops       *hunkOps
	focused   bool
	focus     bool
	splitSeen float32
}

func (g *Git) openDiff(kind diffKind, rel string) {
	g.openDiffSource(diffSource{kind: kind, path: rel})
}

func (g *Git) openDiffSource(src diffSource) {
	g.openSingleDiff(src, false, true)
}

func (g *Git) openDiffWith(src diffSource, preview, focus bool) {
	switch src.kind {
	case diffCommit:
		g.openCommitTabAt(git.Commit{OID: src.rev}, src.path, preview, focus)
	default:
		g.openSingleDiff(src, preview, focus)
	}
}

func (g *Git) openSingleDiff(src diffSource, preview, focus bool) {
	if !g.ready() {
		return
	}
	t := g.diffTabFor(src)
	t.focus = t.focus || focus
	t.load()
	edits := ""
	if src.usesWorkTree() {
		edits = t.abs()
	}
	g.openView(src.id(), g.diffTitle(src), t.view, preview, focus, edits)
}

type viewOpener interface {
	OpenViewWith(id, title string, view func(), preview, focus bool, edits string)
}

func (g *Git) openView(id, title string, view func(), preview, focus bool, edits string) {
	if o, ok := g.h.(viewOpener); ok {
		o.OpenViewWith(id, title, view, preview, focus, edits)
		return
	}
	g.h.OpenView(id, title, view)
}

func (g *Git) diffTabFor(src diffSource) *diffTab {
	id := src.id()
	if t, ok := g.tabs[id]; ok {
		return t
	}
	t := &diffTab{
		g: g, src: src,
		layout:  ui.NewSignal(g.diffOpts.layout),
		loading: ui.NewSignal(false),
		err:     ui.NewSignalFunc[error](nil, nil),
		shown:   ui.NewSignal(diffShown{}),
		caret:   ui.NewSignal(0),
	}
	t.ops = &hunkOps{g: g, src: src, live: func() bool { return t.live }, reload: t.load}
	g.tabs[id] = t
	g.tabOrder = append(g.tabOrder, id)
	if len(g.tabOrder) > maxKeptTabs {
		g.tabs[g.tabOrder[0]].close()
		delete(g.tabs, g.tabOrder[0])
		g.tabOrder = g.tabOrder[1:]
	}
	return t
}

func fileStatusOf(st *git.Status, rel string) git.FileStatus {
	for _, f := range st.Files {
		if f.Path == rel {
			return f
		}
	}
	return git.FileStatus{}
}

func (g *Git) reloadChangedDiffTabs(old, cur *git.Status) {
	if old == nil || cur == nil {
		return
	}
	for _, t := range g.tabs {
		if t.src.kind != diffCommit && fileStatusOf(old, t.src.path) != fileStatusOf(cur, t.src.path) {
			t.load()
		}
	}
}

func (t *diffTab) abs() string {
	return t.g.paths.abs(t.src.path)
}

func (t *diffTab) publish() {
	t.shown.Set(diffShown{state: t.state, engine: t.engine, media: t.media})
}

func (t *diffTab) load() {
	g := t.g
	if !g.ready() {
		return
	}
	t.gen++
	gen := t.gen
	t.loading.Set(true)
	t.err.Set(nil)
	var live *editor.Buffer
	if t.src.usesWorkTree() {
		live = g.h.Buffer(t.abs())
	}
	r, src, abs := g.repo, t.src, t.abs()
	applog.Go(func() {
		if src.kind == diffCommit && src.parent == "" {
			src.parent = commitParent(g.ctx, r, src.rev)
		}
		oldText, newText, err := loadDiffVersions(g.ctx, r, src, abs, live == nil)
		g.post(func() {
			if gen != t.gen {
				return
			}
			if err == nil {
				err = t.apply(oldText, newText, live)
			}
			t.loading.Set(false)
			t.err.Set(err)
		})
	})
}

func (t *diffTab) apply(oldText, newText string, live *editor.Buffer) error {
	media, err := viewer.OpenCompare(t.g.h, t.src.path, oldText, newText)
	t.show(media)
	if err != nil || media != nil {
		t.dropState()
		return err
	}
	if t.state == nil || t.liveBuf != live {
		t.dropState()
		d := &editor.DiffState{Layout: editor.DiffLayout(t.layout.Peek()), SplitPercent: t.g.layout.DiffSplit}
		t.splitSeen = d.SplitPercent
		t.ops.d = d
		d.RenderHunkActions = t.ops.render
		d.RenderFindBar = findwidget.Render
		t.engine = diffmode.NewEngine(t.g.ctx, d, t.g.post)
		t.engine.Install(nil)
		t.state, t.live, t.liveBuf = d, live != nil, live
		t.publish()
	}
	t.engine.SetSource(diffmode.Source{Old: oldText, New: newText, Live: live, Language: t.g.h.Language(t.abs(), newText)})
	return nil
}

func (t *diffTab) show(media *viewer.Compare) {
	if t.media != nil {
		t.media.Close()
	}
	t.media = media
	t.publish()
}

func (t *diffTab) close() {
	t.syncSplit()
	t.dropState()
	t.show(nil)
}

func (t *diffTab) dropState() {
	t.syncSplit()
	if t.engine != nil {
		t.engine.Close()
	}
	t.state, t.engine, t.live, t.liveBuf = nil, nil, false, nil
	t.publish()
}

func (t *diffTab) syncSplit() {
	if t.state != nil && t.state.SplitPercent != t.splitSeen {
		t.splitSeen = t.state.SplitPercent
		t.g.layout.DiffSplit = t.splitSeen
	}
}

func (t *diffTab) view() {
	ui.DynamicOn(t.g.unavailable, func(unavailable bool) {
		if !unavailable {
			t.content()
		}
	})
}

func (t *diffTab) content() {
	g := t.g
	ui.Watch(func() bool { return g.ready() }, func(ready, _ bool) {
		if ready && t.state == nil && t.media == nil && !t.loading.Peek() && t.err.Peek() == nil {
			t.load()
		}
	})
	ui.Watch(func() *editor.Buffer {
		if t.shown.Get().state == nil || !t.live {
			return nil
		}
		return g.h.Buffer(t.abs())
	}, func(buf, _ *editor.Buffer) {
		if buf != nil && buf != t.liveBuf && !t.loading.Peek() {
			t.dropState()
			t.load()
		}
	})
	g.followDiffChoice(t.layout.Get)
	col := ui.Column().Style(s.Width(s.Fill), s.Height(s.Fill))
	ui.Watch(col.FocusWithin, func(in, _ bool) { t.focused = in })
	col.Children(func() {
		t.toolbar()
		t.body()
	})
}

func (t *diffTab) bodyKey() diffBodyKey {
	k := diffBodyKey{err: t.err.Get(), shown: t.shown.Get(), layout: t.layout.Get()}
	if k.shown.engine != nil {
		k.texts = k.shown.engine.Texts()
	}
	k.wrap = t.g.wraps(t.abs())
	return k
}

func (t *diffTab) body() {
	ui.DynamicOn(t.bodyKey, func(k diffBodyKey) {
		switch {
		case k.err != nil && (errors.As(k.err, new(viewer.Notice)) || errors.Is(k.err, errTooLarge)):
			emptyState("Cannot show the diff", k.err.Error())
		case k.err != nil:
			errorState("Cannot load the diff", k.err, t.load)
		case k.shown.media != nil:
			k.shown.media.View().Style(s.Grow(1), s.Width(s.Fill), s.MinHeight(0))
		case k.shown.state == nil || k.texts == (diffmode.Texts{}):
			feedback.DiffSkeleton("Loading diff", multidiff.CountUnknown, multidiff.CountUnknown, t.configure)
		default:
			t.diff(k.shown)
		}
	})
}

func (t *diffTab) diff(sh diffShown) {
	d, eng := sh.state, sh.engine
	t.configure(d)
	eng.Follow()
	if t.focus {
		d.Focus()
		t.focus = false
	}
	t.diffWithBars(d)
	ui.Watch(func() bool { return !eng.Filtered() && t.ops.enabled() }, func(on, _ bool) {
		d.HunkActions = on
		d.Refresh()
	})
	ui.WatchFunc(func() []editor.DiffAnnotation { return eng.Annotations(nil) }, func(a, _ []editor.DiffAnnotation) {
		d.Annotations = a
		d.Refresh()
	}, nil)
	t.g.followDiffOptions(d)
	ui.OnCleanup(t.syncSplit)
}

func (t *diffTab) configure(d *editor.DiffState) {
	d.Layout = editor.DiffLayout(t.layout.Peek())
	t.g.h.ConfigureDiff(d, t.abs())
	t.g.diffOpts.apply(d)
}

func (t *diffTab) toolbar() {
	toolbarRow("Diff Toolbar", func() {
		secondary(t.src.path).Style(s.SingleLine(true), s.Shrink(1), s.MinWidth(0)).TruncateStart().Tooltip(t.src.path)
		ui.Show(t.loading.Get, func() { feedback.Spinner("Loading diff") })
		design.Spacer()
		ui.DynamicOn(func() *editor.DiffState { return t.shown.Get().state }, t.changeStats)
		pane.Separator(true)
		action.Segmented("Diff Layout", t.layout, layoutNames, action.SegmentedOptions{})
		diffModeControls(func() *diffmode.Engine { return t.shown.Get().engine })
		ui.Show(func() bool {
			e := t.shown.Get().engine
			return e != nil && e.Filtered() && (t.live || t.ops.enabled())
		}, func() {
			secondary(readOnlyNote).Style(s.SingleLine(true), s.NoShrink(true))
		})
		t.g.diffOptionsButton()
		t.fileActions()
		action.CommandIconButton(icons.File, openFileCommand)
		iconButton("Reload Diff", icons.Refresh, t.loading.Get, t.load)
	})
}

func (t *diffTab) changeStats(d *editor.DiffState) {
	if d == nil {
		return
	}
	secondary(func() string {
		added, deleted := d.Stats()
		return fmt.Sprintf("+%d \u2212%d", added, deleted)
	}).Style(s.SingleLine(true), s.NoShrink(true))
	secondary(func() string {
		t.caret.Get()
		return diffmode.ChangeSummary(d)
	}).Style(s.SingleLine(true), s.NoShrink(true))
	t.changeButton(previousChangeCommand, "Previous Change", icons.ChevronUp, -1)
	t.changeButton(nextChangeCommand, "Next Change", icons.ChevronDown, 1)
}

func (t *diffTab) fileActions() {
	g, rel := t.g, t.src.path
	switch t.src.kind {
	case diffWorkTree, diffUntracked:
		iconButton("Stage Changes", icons.Plus, g.isBusy, func() {
			g.doSimple("Stage", func(ctx context.Context, r repo) error { return r.StageFiles(ctx, rel) }, t.load)
		})
	case diffStaged:
		iconButton("Unstage Changes", icons.Minus, g.isBusy, func() {
			g.doSimple("Unstage", func(ctx context.Context, r repo) error { return r.UnstageFiles(ctx, rel) }, t.load)
		})
	}
	switch t.src.kind {
	case diffWorkTree:
		rangeMenu(stageSelectedRangesCommand, revertSelectedRangesCommand)
	case diffStaged:
		rangeMenu(unstageSelectedRangesCommand)
	}
}

func rangeMenu(ids ...string) {
	action.MenuIconButton(icons.More, moreActionsLabel, action.IconOptions{}, func(m *ui.Menu) {
		for _, id := range ids {
			action.CommandItem(m, id)
		}
	})
}
