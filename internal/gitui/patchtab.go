package gitui

import (
	"context"
	"errors"
	"fmt"

	"github.com/ZerGo0/editor/internal/applog"
	"github.com/ZerGo0/editor/internal/design/list"
	"github.com/ZerGo0/editor/internal/git"
	"github.com/ZerGo0/editor/internal/git/diffmode"
	"github.com/ZerGo0/editor/internal/icons"
	"github.com/ZerGo0/editor/internal/multidiff"
	s "github.com/egoist/mygo/style"
	"github.com/egoist/mygo/ui"
	"github.com/egoist/mygo/ui/editor"
)

type patchItem struct {
	header      bool
	title       string
	detail      string
	code        byte
	src         *diffSource
	patch       *editor.FilePatch
	commit      *git.Commit
	note        string
	binary      bool
	adds        int
	dels        int
	counted     bool
	size        int64
	fingerprint string
	row         *changeRow
	full        bool
}

type patchOpen struct {
	reveal  string
	preview bool
	focus   bool
	prepare func(t *patchTab)
}

type patchTab struct {
	g       *Git
	id      string
	title   *ui.Signal[string]
	load    func(ctx context.Context, r repo) ([]patchItem, error)
	quick   func() []patchItem
	prepare func()
	items   *ui.Signal[[]patchItem]
	loaded  *ui.Signal[bool]
	loading *ui.Signal[bool]
	err     *ui.Signal[error]
	gen     int
	view    *multidiff.View

	decorate func([]multidiff.Entry) []multidiff.Entry

	placeholder *multidiff.View
}

func newPatchTab(g *Git, id, title string, view *multidiff.View) *patchTab {
	placeholder := g.newDiffView()
	placeholder.SetEntries(placeholderEntries())
	return &patchTab{
		g: g, id: id, view: view, placeholder: placeholder,
		title:   ui.NewSignal(title),
		items:   ui.NewSignalFunc[[]patchItem](nil, nil),
		loaded:  ui.NewSignal(false),
		loading: ui.NewSignal(false),
		err:     ui.NewSignalFunc[error](nil, nil),
	}
}

func (g *Git) openPatchTab(id, title string, load func(ctx context.Context, r repo) ([]patchItem, error)) {
	g.openPatchTabWith(id, title, load, patchOpen{focus: true})
}

func (g *Git) openPatchTabWith(id, title string, load func(ctx context.Context, r repo) ([]patchItem, error), o patchOpen) {
	if !g.ready() {
		return
	}
	t := g.patchTabFor(id, title)
	t.load = load
	if o.prepare != nil {
		o.prepare(t)
	}
	if o.reveal != "" {
		t.view.RevealPath(o.reveal)
	}
	if o.focus {
		t.view.Focus()
	}
	t.reload()
	g.openView(id, title, t.render, o.preview, o.focus, "")
}

func (g *Git) patchTabFor(id, title string) *patchTab {
	if t, ok := g.patchTabs[id]; ok {
		return t
	}
	t := newPatchTab(g, id, title, g.newDiffView())
	g.patchTabs[id] = t
	g.patchOrder = append(g.patchOrder, id)
	if len(g.patchOrder) > maxKeptTabs {
		g.patchTabs[g.patchOrder[0]].view.Close()
		delete(g.patchTabs, g.patchOrder[0])
		g.patchOrder = g.patchOrder[1:]
	}
	return t
}

func (g *Git) reloadGroupTabs() {
	for _, t := range g.patchTabs {
		if t.prepare != nil && t.loaded.Peek() {
			t.reload()
		}
	}
	for _, t := range g.reviews {
		t.reload()
	}
}

func (t *patchTab) reload() {
	g := t.g
	if !g.ready() {
		return
	}
	if t.prepare != nil {
		t.prepare()
	}
	t.gen++
	gen, r, load := t.gen, g.repo, t.load
	t.loading.Set(true)
	t.err.Set(nil)
	if !t.loaded.Peek() && t.quick != nil {
		t.items.Set(t.quick())
		t.view.SetEntries(t.entries(r))
		t.loaded.Set(true)
	}
	applog.Go(func() {
		items, err := load(g.ctx, r)
		g.post(func() {
			if gen != t.gen {
				return
			}
			if err == nil {
				t.items.Set(items)
				t.view.SetEntries(t.entries(r))
			}
			t.loading.Set(false)
			t.err.Set(err)
			t.loaded.Set(true)
		})
	})
}

func (t *patchTab) options() multidiff.Options {
	g := t.g
	return multidiff.Options{
		Label: t.title.Peek(),
		Set:   t.id,
		Ctx:   g.ctx,
		Post:  g.post,
		Host:  g.h,
		Configure: func(d *editor.DiffState, rel string) {
			g.h.ConfigureDiff(d, g.paths.abs(rel))
			g.diffOpts.apply(d)
		},
		Language: func(rel, text string) *editor.Language { return g.h.Language(g.paths.abs(rel), text) },
		Viewed:   g.viewed,
		OpenFile: t.openFile,
		Busy:     t.loading.Get,
		Toolbar: func() {
			g.diffOptionsButton()
			iconButton("Reload Changes", icons.Refresh, t.loading.Get, t.reload)
		},
	}
}

func (t *patchTab) openFile(rel string) {
	line := -1
	if path, at, ok := t.view.Caret(); ok && path == rel {
		line = at
	}
	t.g.openSources([]sourceLine{{rel: rel, line: line}})
}

type patchBody struct {
	err    string
	loaded bool
	empty  bool
}

func (t *patchTab) wantsLoad() bool {
	g := t.g
	return !t.loaded.Get() && !t.loading.Get() && t.err.Get() == nil && (t.load != nil || t.prepare != nil) && g.ready() && g.status() != nil
}

func (t *patchTab) bodyKey() patchBody {
	k := patchBody{loaded: t.loaded.Get(), empty: len(t.items.Get()) == 0}
	if err := t.err.Get(); err != nil {
		k.err = err.Error()
	}
	return k
}

func (t *patchTab) render() {
	g := t.g
	ui.DynamicOn(g.unavailable, func(unavailable bool) {
		if unavailable {
			return
		}
		ui.Watch(t.wantsLoad, func(want, _ bool) {
			if want {
				t.reload()
			}
		})
		ui.Column().Style(s.Width(s.Fill), s.Height(s.Fill)).Children(func() {
			ui.DynamicOn(t.bodyKey, func(k patchBody) {
				switch {
				case k.err != "":
					errorState("Cannot load the changes", t.err.Peek(), t.reload)
				case !k.loaded:
					t.skeleton()
				case k.empty:
					emptyState("No changes", "")
				default:
					g.followDiffChoice(t.view.Layout)
					g.followTree(t.view)
					t.view.Render(t.options())
				}
			})
		})
	})
}

func (t *patchTab) entries(r repo) []multidiff.Entry {
	g := t.g
	items := t.items.Peek()
	entries := make([]multidiff.Entry, 0, len(items))
	seen := map[string]int{}
	for i := range items {
		it := items[i]
		var e multidiff.Entry
		switch {
		case it.header:
			e.Title = it.title
			e.Section = func() {
				list.Row(list.State{}, list.Item{Label: it.title, Strong: true, Description: it.detail, Icon: icons.Commit})
			}
		case it.commit != nil:
			e.Title = it.commit.Subject
			e.Section = g.commitSection(*it.commit, it.full)
		default:
			e = t.fileEntry(r, it)
		}
		e.Key = uniqueKey(seen, fmt.Sprintf("%d:%s", i, it.title))
		if it.src != nil {
			e.Key = uniqueKey(seen, it.src.id())
		}
		entries = append(entries, e)
	}
	if t.decorate != nil {
		return t.decorate(entries)
	}
	return entries
}

func uniqueKey(seen map[string]int, key string) string {
	seen[key]++
	if n := seen[key]; n > 1 {
		return fmt.Sprintf("%s#%d", key, n)
	}
	return key
}

func (t *patchTab) fileEntry(r repo, it patchItem) multidiff.Entry {
	g := t.g
	e := multidiff.Entry{
		Path: it.title, OldPath: it.detail, Status: gitStatus(it.code), Adds: multidiff.CountUnknown, Dels: multidiff.CountUnknown,
		Size: it.size, Fingerprint: it.fingerprint, Binary: it.binary, Note: it.note, Patch: it.patch,
	}
	if it.counted {
		e.Adds, e.Dels = it.adds, it.dels
	}
	if it.src == nil {
		return e
	}
	src := *it.src
	abs := g.paths.abs(src.path)
	ops := &hunkOps{g: g, src: src, reload: t.reload}
	ops.live = func() bool { return src.usesWorkTree() && g.h.Buffer(abs) != nil }
	if src.usesWorkTree() {
		e.Live = func() *editor.Buffer { return g.h.Buffer(abs) }
	}
	e.Load = func(ctx context.Context, live bool) (string, string, error) {
		oldText, newText, err := loadDiffVersions(ctx, r, src, abs, !live)
		if err != nil {
			return "", "", noteError(err)
		}
		return oldText, newText, nil
	}
	e.Setup = func(d *editor.DiffState, _ *diffmode.Engine) {
		ops.d = d
		d.RenderHunkActions = ops.render
	}
	e.Mount = func(d *editor.DiffState, eng *diffmode.Engine) {
		g.followDiffOptions(d)
		ui.Watch(func() bool { return !eng.Filtered() && ops.enabled() }, func(on, _ bool) {
			d.HunkActions = on
			d.Refresh()
		})
	}
	e.Actions = func() { t.fileActions(it, src) }
	return e
}

func noteError(err error) error {
	if errors.Is(err, errTooLarge) {
		return multidiff.Note(err.Error())
	}
	return err
}

func (t *patchTab) fileActions(it patchItem, src diffSource) {
	g := t.g
	switch src.kind {
	case diffWorkTree, diffUntracked, diffHead:
		iconButton("Stage Changes", icons.Plus, g.isBusy, func() { g.stage(src.path) })
		if it.row != nil {
			iconButton("Discard Changes", icons.Undo, g.isBusy, func() { g.rollback([]changeRow{*it.row}) })
		}
	case diffStaged:
		iconButton("Unstage Changes", icons.Minus, g.isBusy, func() { g.unstage(src.path) })
	}
	iconButton("Open Single File Diff", icons.Preview, nil, func() { g.openSingleDiff(src, false, true) })
}

func fileDiffItems(fds []git.FileDiff) []patchItem {
	items := make([]patchItem, 0, len(fds))
	for _, fd := range fds {
		it := patchItem{title: fd.Path(), code: 'M', binary: fd.Binary}
		it.adds, it.dels, it.counted = diffCounts(fd), diffDels(fd), true
		switch {
		case fd.IsNew():
			it.code = 'A'
		case fd.IsDeleted():
			it.code = 'D'
		case fd.IsRename():
			it.code, it.detail = 'R', fd.OldPath
		}
		if fd.Binary {
			items = append(items, it)
			continue
		}
		fps, err := editor.ParsePatch(string(git.BuildPatch(fd, func(int, int) bool { return true }, false)))
		switch {
		case err != nil:
			it.note = "Cannot show this change: " + err.Error()
		case len(fps) == 0:
			it.note = "This change has no text lines."
		default:
			it.patch = &fps[0]
		}
		items = append(items, it)
	}
	return items
}
