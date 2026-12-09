package workspace

import (
	"errors"
	"io/fs"
	"path/filepath"
	"time"

	"github.com/ZerGo0/editor/internal/design/detail"
	"github.com/ZerGo0/editor/internal/design/feedback"
	"github.com/ZerGo0/editor/internal/design/token"
	"github.com/ZerGo0/editor/internal/errtext"
	"github.com/ZerGo0/editor/internal/largefile"
	"github.com/ZerGo0/editor/internal/layout"
	s "github.com/egoist/mygo/style"
	"github.com/egoist/mygo/ui"
	"github.com/egoist/mygo/ui/editor"
)

const (
	loadingLabel  = "Loading"
	tryAgainLabel = "Try Again"
)

type contentState uint8

const (
	stateEmpty contentState = iota
	stateVirtual
	stateClosedView
	stateLoading
	stateFailed
	stateViewer
	stateLarge
	statePending
	stateUnsupported
	stateEditor
)

type wrapKey struct {
	on     bool
	column int
}

type contentKey struct {
	tab   *layout.Tab
	path  string
	state contentState
	entry *docEntry
	wrap  wrapKey
}

func (w *Workspace) group(g *layout.Group) {
	ui.Column().Key(g.ID).Style(s.Width(s.Fill), s.Height(s.Fill), s.MinWidth(0)).Children(func() {
		ui.Show(func() bool {
			w.trackLayout()
			return g.ActiveTab() != nil
		}, func() {
			w.tabBar(g)
			w.breadcrumbs(g)
		})
		drop := w.areaDrop(g)
		area := ui.Column().Style(s.Grow(1), s.Width(s.Fill), s.MinHeight(0), s.MinWidth(0), s.Overflow(s.Clip))
		area.Children(func() {
			ui.DynamicOn(func() contentKey { return w.contentOf(g) }, func(k contentKey) { w.content(g, k) })
			drop.overlay()
		})
		w.attachAreaDrop(area, g, drop)
	})
}

func (w *Workspace) contentOf(g *layout.Group) contentKey {
	w.trackLayout()
	t := g.ActiveTab()
	if t == nil {
		return contentKey{}
	}
	k := contentKey{tab: t, path: t.Path}
	if _, ok := w.virtual[t.Path]; ok {
		w.config.Get()
		on, column := w.wrapping(true, t.Path)
		k.state, k.wrap = stateVirtual, wrapKey{on, column}
		return k
	}
	if isVirtual(t.Path) {
		k.state = stateClosedView
		return k
	}
	e := w.docs[t.Path]
	k.entry = e
	switch {
	case e == nil || e.loading:
		k.state = stateLoading
	case e.err != nil:
		k.state = stateFailed
	case e.kind.ReplacesEditor():
		k.state = stateViewer
	case e.doc.Large != nil:
		k.state = stateLarge
	case t.Editor != nil:
		k.state = stateEditor
	case e.doc.Editable():
		k.state = statePending
	default:
		k.state = stateUnsupported
	}
	return k
}

func (w *Workspace) content(g *layout.Group, k contentKey) {
	tab := k.tab
	if tab == nil {
		w.watermark()
		return
	}
	w.mountTab = tab.Path
	defer func() { w.mountTab = "" }()
	switch k.state {
	case stateVirtual:
		v := w.virtual[tab.Path]
		w.focusContent(g, tab, v.focus, nil)
		v.view()
	case stateClosedView:
		placeholder("This view is closed", "Open it again from the View menu.")
	case stateLoading:
		w.loadingContent(k.entry)
	case stateFailed:
		w.openFailed(tab.Path, k.entry.err)
	case stateViewer:
		w.viewerContent(g, tab, k.entry)
	case stateLarge:
		w.largeContent(g, tab, k.entry)
	case stateUnsupported:
		placeholder("Cannot show this file", unsupportedReason(k.entry))
	case stateEditor:
		w.editorContent(g, tab)
	}
}

func (w *Workspace) loadingContent(e *docEntry) {
	c := ui.Current()
	wait := time.Duration(0)
	if e != nil {
		wait = token.SpinnerDelay - time.Since(e.since)
	}
	shown := ui.NewSignal(wait <= 0)
	if wait > 0 {
		ui.OnCleanup(c.After(wait, func() { shown.Set(true) }))
	}
	ui.Show(shown, func() { detail.Loading(loadingLabel) })
}

func (w *Workspace) largeState(e *docEntry) *largefile.State {
	if e.large == nil {
		e.large = &largefile.State{Doc: e.doc.Large, Find: w.search.widget}
	}
	return e.large
}

func (w *Workspace) largeOf(tab *layout.Tab) *largefile.State {
	if tab == nil {
		return nil
	}
	if e := w.docs[tab.Path]; e != nil && e.doc != nil && e.doc.Large != nil {
		return w.largeState(e)
	}
	return nil
}

func (w *Workspace) largeContent(g *layout.Group, tab *layout.Tab, e *docEntry) {
	large := w.largeState(e)
	el := largefile.View(large).Style(s.Grow(1), s.Width(s.Fill)).Key(tab.ID)
	w.focusContent(g, tab, large.Focus, el.FocusWithin)
}

func (w *Workspace) editorContent(g *layout.Group, tab *layout.Tab) {
	st := tab.Editor
	w.configure(st, tab.Path)
	w.decorateCode(tab)
	w.applyDiffBase(tab)
	var el ui.Element
	editor.View(st).Style(s.Grow(1), s.Width(s.Fill)).Key(tab.ID).Label(w.tabTitle(tab.Path)).Ref(&el)
	w.editorEls[tab] = el
	w.trackCursor(tab)
	ui.OnCleanup(func() {
		if w.editorEls[tab] == el {
			delete(w.editorEls, tab)
		}
	})
	w.focusContent(g, tab, func() { el.Focus() }, el.FocusWithin)
	w.commitMessageActions(tab)
}

func (w *Workspace) editorElement(t *layout.Tab) (ui.Element, bool) {
	el, ok := w.editorEls[t]
	return el, ok && el.Valid()
}

func (w *Workspace) focusContent(g *layout.Group, tab *layout.Tab, focus func(), within func() bool) {
	c := ui.Current()
	if focus != nil {
		ui.Watch(w.focusTab.Get, func(want, _ *layout.Tab) {
			if want != tab {
				return
			}
			w.focusTab.Set(nil)
			c.Post(focus)
		})
	}
	if within == nil {
		return
	}
	ui.OnCleanup(func() {
		if w.focusedTab == tab {
			w.focusedTab = nil
		}
	})
	ui.Watch(within, func(in, _ bool) {
		switch {
		case in:
			w.setActive(g)
			w.focusedTab = tab
			w.autoSave(tab)
		case w.focusedTab == tab:
			w.focusedTab = nil
			w.autoSave(nil)
		}
	})
}

func (w *Workspace) openFailed(path string, err error) {
	o := feedback.EmptyOptions{Title: "Cannot open " + filepath.Base(path), Message: errtext.Text(err), Action: tryAgainLabel,
		OnAction: func() {
			delete(w.docs, path)
			w.layoutChanged()
		}}
	if !errors.Is(err, fs.ErrNotExist) {
		o.Link, o.OnLink = revealInFinderLabel, func() { w.revealInFinder(path) }
	}
	detail.Centered(func() { feedback.Empty(o) })
}

func placeholder(title, message string) {
	placeholderAction(title, message, "", nil)
}

func placeholderAction(title, message, label string, run func()) {
	detail.Centered(func() {
		feedback.Empty(feedback.EmptyOptions{Title: title, Message: message, Action: label, OnAction: run})
	})
}
