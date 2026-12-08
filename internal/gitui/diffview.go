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
	"github.com/ZerGo0/editor/internal/plural"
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

type diffTab struct {
	g       *Git
	src     diffSource
	state   *editor.DiffState
	engine  *diffmode.Engine
	live    bool
	liveBuf *editor.Buffer
	media   *viewer.Compare
	layout  int
	loading bool
	err     error
	gen     int
	bar     diffBar
	ops     *hunkOps
	focused bool
	focus   bool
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
	g.openView(src.id(), g.diffTitle(src), t.view, preview, focus)
}

type viewOpener interface {
	OpenViewWith(id, title string, view func(), preview, focus bool)
}

func (g *Git) openView(id, title string, view func(), preview, focus bool) {
	if o, ok := g.h.(viewOpener); ok {
		o.OpenViewWith(id, title, view, preview, focus)
		return
	}
	g.h.OpenView(id, title, view)
}

func (g *Git) diffTabFor(src diffSource) *diffTab {
	id := src.id()
	if t, ok := g.tabs[id]; ok {
		return t
	}
	t := &diffTab{g: g, src: src, layout: g.diffOpts.layout}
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

func (t *diffTab) abs() string {
	return t.g.paths.abs(t.src.path)
}

func (t *diffTab) load() {
	g := t.g
	if !g.ready() {
		return
	}
	t.gen++
	gen := t.gen
	t.loading, t.err = true, nil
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
			t.loading, t.err = false, err
			if err == nil {
				t.err = t.apply(oldText, newText, live)
			}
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
		d := &editor.DiffState{Layout: editor.DiffLayout(t.layout), SplitPercent: t.g.layout.DiffSplit}
		t.ops.d = d
		d.RenderHunkActions = t.ops.render
		d.RenderFindBar = findwidget.Render
		t.engine = diffmode.NewEngine(t.g.ctx, d, t.g.post)
		t.engine.Install(nil)
		t.state, t.live, t.liveBuf = d, live != nil, live
	}
	t.engine.SetSource(diffmode.Source{Old: oldText, New: newText, Live: live, Language: t.g.h.Language(t.abs(), newText)})
	return nil
}

func (t *diffTab) show(media *viewer.Compare) {
	if t.media != nil {
		t.media.Close()
	}
	t.media = media
}

func (t *diffTab) close() {
	t.dropState()
	t.show(nil)
}

func (t *diffTab) dropState() {
	if t.engine != nil {
		t.engine.Close()
	}
	t.state, t.engine, t.live, t.liveBuf = nil, nil, false, nil
}

func (t *diffTab) view() {
	if t.g.unavailable() {
		return
	}
	if t.state == nil && t.media == nil && !t.loading && t.err == nil {
		t.load()
	}
	if t.live && t.state != nil && t.g.h.Buffer(t.abs()) != t.liveBuf && !t.loading {
		t.dropState()
		t.load()
	}
	if t.engine != nil {
		t.engine.Refresh()
	}
	col := ui.Column().Style(s.Width(s.Fill), s.Height(s.Fill))
	t.focused = col.FocusWithin()
	col.Children(func() {
		before := currentDiffChoice(t.layout)
		t.toolbar()
		t.g.noteDiffChoice(before, t.layout)
		t.body()
	})
}

func (t *diffTab) body() {
	c := ui.Current()
	switch {
	case t.err != nil && (errors.As(t.err, new(viewer.Notice)) || errors.Is(t.err, errTooLarge)):
		emptyState("Cannot show the diff", t.err.Error())
	case t.err != nil:
		errorState("Cannot load the diff", t.err, t.load)
	case t.media != nil:
		// TODO(mygo 1.0): c.Key is gone: give an element its key with .Key(k), and keyed rows with ui.For
		t.media.View(c.Key("media")).Grow(1).FillWidth().MinHeight(0)
	case t.state == nil || !t.engine.Ready():
		feedback.DiffSkeleton("Loading diff", multidiff.CountUnknown, multidiff.CountUnknown, t.configure)
	default:
		t.configure(t.state)
		t.state.HunkActions = t.ops.enabled() && !t.engine.Filtered()
		t.state.Annotations = t.engine.Annotations(nil)
		if t.focus {
			t.state.Focus()
			t.focus = false
		}
		split := t.state.SplitPercent
		t.diffWithBars()
		if t.state.SplitPercent != split {
			t.g.layout.DiffSplit = t.state.SplitPercent
		}
	}
}

func (t *diffTab) configure(d *editor.DiffState) {
	d.Layout = editor.DiffLayout(t.layout)
	t.g.h.ConfigureDiff(d, t.abs())
	t.g.diffOpts.apply(d)
}

func (t *diffTab) toolbar() {
	toolbarRow("Diff Toolbar", func() {
		secondary(t.src.path).Style(s.SingleLine(true), s.Shrink(1), s.MinWidth(0)).TruncateStart().Tooltip(t.src.path)
		if t.loading {
			feedback.Spinner("Loading diff")
		}
		design.Spacer()
		if d := t.state; d != nil {
			added, deleted := d.Stats()
			secondary(fmt.Sprintf("+%d \u2212%d", added, deleted)).Style(s.SingleLine(true), s.NoShrink(true))
			hunks := d.Hunks()
			i, _ := d.CurrentHunk()
			label := plural.Count(len(hunks), "change", "changes")
			if i >= 0 && len(hunks) > 0 {
				label = fmt.Sprintf("%d of %d", i+1, len(hunks))
			}
			secondary(label).Style(s.SingleLine(true), s.NoShrink(true))
			t.changeButton(previousChangeCommand, "Previous Change", icons.ChevronUp, -1)
			t.changeButton(nextChangeCommand, "Next Change", icons.ChevronDown, 1)
		}
		pane.Separator(true)
		action.Segmented("Diff Layout", &t.layout, layoutNames, action.SegmentedOptions{})
		diffModeControls(t.engine)
		if t.engine != nil && t.engine.Filtered() && (t.live || t.ops.enabled()) {
			secondary(readOnlyNote).Style(s.SingleLine(true), s.NoShrink(true))
		}
		t.g.diffOptionsButton()
		t.fileActions()
		action.CommandIconButton(icons.File, openFileCommand)
		if iconButton("Reload Diff", icons.Refresh, t.loading) {
			t.load()
		}
	})
}

func (t *diffTab) fileActions() {
	g, rel := t.g, t.src.path
	busy := g.busy.Get() != ""
	switch t.src.kind {
	case diffWorkTree, diffUntracked:
		if iconButton("Stage Changes", icons.Plus, busy) {
			g.doSimple("Stage", func(ctx context.Context, r repo) error { return r.StageFiles(ctx, rel) }, t.load)
		}
	case diffStaged:
		if iconButton("Unstage Changes", icons.Minus, busy) {
			g.doSimple("Unstage", func(ctx context.Context, r repo) error { return r.UnstageFiles(ctx, rel) }, t.load)
		}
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
