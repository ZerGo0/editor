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

func (w *Workspace) group(g *layout.Group) {
	ui.Column().Key(g.ID).Style(s.Width(s.Fill), s.Height(s.Fill), s.MinWidth(0)).Children(func() {
		tab := g.ActiveTab()
		if tab != nil {
			w.tabBar(g)
			w.breadcrumbs(g, tab)
		}
		area := ui.Column().Style(s.Grow(1), s.Width(s.Fill), s.MinHeight(0), s.MinWidth(0), s.Overflow(s.Clip))
		area.Children(func() {
			if tab == nil {
				w.watermark()
			} else {
				w.content(g, tab)
			}
			w.areaDrop(area, g)
		})
	})
}

func (w *Workspace) content(g *layout.Group, tab *layout.Tab) {
	c := ui.Current()
	w.drawingTab = tab.Path
	defer func() { w.drawingTab = "" }()
	if v, ok := w.virtual[tab.Path]; ok {
		if w.focusTab == tab && v.focus != nil {
			w.focusTab = nil
			v.focus()
		}
		v.view()
		return
	}
	if isVirtual(tab.Path) {
		placeholder("This view is closed", "Open it again from the View menu.")
		return
	}
	e := w.ensureEditor(tab)
	switch {
	case e.loading:
		w.applyDiffBase(tab)
		if wait := token.SpinnerDelay - time.Since(e.since); wait > 0 {
			// TODO(mygo 1.0): c.After(d) asked for a frame later; c.After(d, fn) runs fn then (returning a cancel func): change state in fn
			c.After(wait)
			return
		}
		detail.Loading(loadingLabel)
	case e.err != nil:
		w.openFailed(tab.Path, e.err)
	case e.kind.ReplacesEditor():
		w.viewerContent(g, tab, e)
	case e.doc.Large != nil:
		if e.large == nil {
			e.large = &largefile.State{Doc: e.doc.Large, Find: w.search.widget}
		}
		// TODO(mygo 1.0): c.Key is gone: give an element its key with .Key(k), and keyed rows with ui.For
		largefile.View(c.Key(tab.ID), e.large).Grow(1).FillWidth()
		tab.Preview = tab.Preview && !e.doc.Modified()
		w.focusContent(g, tab, e.large.Handle())
	case tab.Editor == nil:
		placeholder("Cannot show this file", unsupportedReason(e))
	default:
		if tab.Preview && e.doc.Modified() {
			tab.Preview = false
		}
		w.configure(tab.Editor, tab.Path)
		w.decorateCode(tab)
		w.applyDiffBase(tab)
		editor.View(c.Key(tab.ID), tab.Editor).Grow(1).FillWidth().Label(w.tabTitle(tab.Path)).Bind(&tab.Handle)
		w.focusContent(g, tab, &tab.Handle)
		w.commitMessageActions(tab)
	}
}

// TODO(mygo 1.0): ui.Handle is gone: an ui.Element lasts as long as the element; keep it with .Ref(&el)
func (w *Workspace) focusContent(g *layout.Group, tab *layout.Tab, h *ui.Handle) {
	if w.focusTab == tab {
		h.Focus()
		w.focusTab = nil
	}
	if h.FocusWithin() {
		w.active = g
		w.focusedTab = tab
	}
}

func (w *Workspace) openFailed(path string, err error) {
	o := feedback.EmptyOptions{Title: "Cannot open " + filepath.Base(path), Message: errtext.Text(err), Action: tryAgainLabel,
		OnAction: func() { delete(w.docs, path) }}
	if !errors.Is(err, fs.ErrNotExist) {
		o.Link, o.OnLink = revealInFinderLabel, func() { w.revealInFinder(path) }
	}
	detail.Centered(func() { feedback.Empty(o) })
}

func placeholder(title, message string) {
	detail.Centered(func() { feedback.Empty(feedback.EmptyOptions{Title: title, Message: message}) })
}
