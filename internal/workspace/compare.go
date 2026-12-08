package workspace

import (
	"fmt"
	"os"
	"path/filepath"

	"github.com/ZerGo0/editor/internal/applog"
	"github.com/ZerGo0/editor/internal/design"
	"github.com/ZerGo0/editor/internal/design/action"
	"github.com/ZerGo0/editor/internal/design/feedback"
	"github.com/ZerGo0/editor/internal/design/pane"
	"github.com/ZerGo0/editor/internal/design/token"
	"github.com/ZerGo0/editor/internal/document"
	"github.com/ZerGo0/editor/internal/git/diffmode"
	"github.com/ZerGo0/editor/internal/icons"
	"github.com/ZerGo0/editor/internal/multidiff"
	"github.com/ZerGo0/editor/internal/plural"
	"github.com/egoist/mygo"
	s "github.com/egoist/mygo/style"
	"github.com/egoist/mygo/ui"
	"github.com/egoist/mygo/ui/editor"
)

const (
	compareSavedPrefix     = "compare-saved:"
	compareClipboardPrefix = "compare-clipboard:"
	compareToolbarLabel    = "Compare Toolbar"
	compareLoadingLabel    = "Loading comparison"
	compareArrow           = " \u2194 "
	previousChangeLabel    = "Previous Change"
	nextChangeLabel        = "Next Change"
)

type compareTab struct {
	path     string
	saved    bool
	live     *editor.Buffer
	state    *editor.DiffState
	engine   *diffmode.Engine
	modified bool
	caret    *ui.Signal[int]
}

func (w *Workspace) activeTextDoc() *document.Document {
	d := w.docOf(w.active.ActiveTab())
	if d == nil || !d.Editable() {
		return nil
	}
	return d
}

func (w *Workspace) CompareWithSaved() {
	if d := w.activeTextDoc(); d != nil {
		w.compareWithSaved(d)
	}
}

func (w *Workspace) compareWithSaved(d *document.Document) {
	if !onDisk(d.Path) {
		return
	}
	path, name := d.Path, filepath.Base(d.Path)
	applog.Go(func() {
		data, err := os.ReadFile(path)
		w.update(func() {
			if err != nil {
				w.showError("Cannot compare "+name, err)
				return
			}
			w.openCompare(compareSavedPrefix+path, name+" (in file)"+compareArrow+name, path, string(data), true)
		})
	})
}

func (w *Workspace) CompareWithClipboard() {
	d := w.activeTextDoc()
	if d == nil {
		return
	}
	w.openCompare(compareClipboardPrefix+d.Path, "Clipboard"+compareArrow+w.tabTitle(d.Path), d.Path, mygo.Clipboard.ReadText(), false)
}

func (w *Workspace) openCompare(id, title, path, old string, saved bool) {
	live := w.Buffer(path)
	if live == nil {
		return
	}
	ct := &compareTab{path: path, saved: saved, live: live, state: &editor.DiffState{}, caret: ui.NewSignal(0)}
	ct.engine = diffmode.NewEngine(w.ctx, ct.state, w.update)
	ct.engine.Install(nil)
	ct.engine.SetSource(diffmode.Source{Old: old, New: live.String(), Live: live, Language: live.Language()})
	p := virtualPrefix + id
	if prev := w.virtual[p]; prev != nil && prev.close != nil {
		prev.close()
	}
	w.virtual[p] = &virtualTab{title: title, view: func() { w.compareView(ct) }, close: ct.engine.Close}
	w.OpenFile(p, false, true)
}

func (w *Workspace) compareView(ct *compareTab) {
	ui.DynamicOn(func() bool { return w.Buffer(ct.path) == ct.live }, func(open bool) {
		if !open {
			placeholder("This file is closed", "Open "+filepath.Base(ct.path)+" again to compare it.")
			return
		}
		w.compareBody(ct)
	})
}

func (w *Workspace) compareBody(ct *compareTab) {
	tab := w.mountTab
	configure := func(d *editor.DiffState) {
		w.mountTab = tab
		defer func() { w.mountTab = "" }()
		w.ConfigureDiff(d, ct.path)
	}
	if ct.saved {
		ui.Watch(func() bool { return w.compareModified(ct) }, func(modified, _ bool) { w.syncSavedSide(ct, modified) })
	}
	ct.engine.Follow()
	started := false
	ui.Watch(w.config.Get, func(int, int) {
		if started {
			configure(ct.state)
			ct.state.Refresh()
		}
		started = true
	})
	ui.Column().Style(s.Width(s.Fill), s.Height(s.Fill)).Children(func() {
		w.compareToolbar(ct)
		ui.DynamicOn(ct.engine.Texts, func(t diffmode.Texts) {
			if t == (diffmode.Texts{}) {
				feedback.DiffSkeleton(compareLoadingLabel, multidiff.CountUnknown, multidiff.CountUnknown, configure)
				return
			}
			configure(ct.state)
			c := ui.Current()
			ui.Column().Style(s.Grow(1), s.Width(s.Fill), s.MinHeight(0)).ObserveInput(func(ev ui.InputEvent) {
				switch ev.Kind {
				case ui.InputKeyDown, ui.InputPointerDown, ui.InputPointerUp:
					c.Post(func() { ct.caret.Update(func(n int) int { return n + 1 }) })
				}
			}).Children(func() {
				editor.DiffView(ct.state).Style(s.Grow(1), s.Width(s.Fill), s.MinHeight(0)).Key("compare")
			})
		})
	})
}

func (w *Workspace) compareModified(ct *compareTab) bool {
	w.activity.Get()
	d := w.doc(ct.path)
	return d != nil && d.Modified()
}

func (w *Workspace) syncSavedSide(ct *compareTab, modified bool) {
	if ct.modified && !modified {
		ct.engine.SetSource(diffmode.Source{Old: ct.live.String(), New: ct.live.String(), Live: ct.live, Language: ct.live.Language()})
	}
	ct.modified = modified
}

func (w *Workspace) compareToolbar(ct *compareTab) {
	pane.Toolbar(compareToolbarLabel, func() {
		ui.Row().Style(s.Width(s.Fill), s.MinWidth(0), s.Padding(0, token.PadRow.Px()), s.Gap(token.GapControl.Px()), s.Align(s.Center)).Children(func() {
			design.Text(w.rel(ct.path), token.TextLabel).Style(s.SingleLine(true), s.Shrink(1), s.MinWidth(0)).TruncateStart().Tooltip(ct.path)
			design.Spacer()
			d := ct.state
			design.Text(func() string {
				ct.caret.Get()
				ct.engine.Texts()
				hunks := d.Hunks()
				i, _ := d.CurrentHunk()
				switch {
				case i >= 0 && len(hunks) > 0:
					return fmt.Sprintf("%d of %d", i+1, len(hunks))
				case len(hunks) == 1:
					return "1 change"
				}
				return plural.Count(len(hunks), "change", "changes")
			}, token.TextLabel).Style(s.SingleLine(true), s.Shrink(0))
			action.IconButton(icons.ChevronUp, previousChangeLabel, action.IconOptions{Disabled: func() bool { return ct.step(-1) < 0 }}).OnClick(func() { ct.goTo(-1) })
			action.IconButton(icons.ChevronDown, nextChangeLabel, action.IconOptions{Disabled: func() bool { return ct.step(1) < 0 }}).OnClick(func() { ct.goTo(1) })
		})
	})
}

func (ct *compareTab) step(delta int) int {
	ct.caret.Get()
	ct.engine.Texts()
	d := ct.state
	i, _ := d.CurrentHunk()
	target := i + delta
	if target < 0 || target >= len(d.Hunks()) {
		return -1
	}
	return target
}

func (ct *compareTab) goTo(delta int) {
	if target := ct.step(delta); target >= 0 {
		ct.state.GoToHunk(target)
		ct.caret.Update(func(n int) int { return n + 1 })
	}
}
