package workspace

import (
	"slices"

	"github.com/ZerGo0/editor/internal/applog"
	"github.com/ZerGo0/editor/internal/document"
	"github.com/ZerGo0/editor/internal/layout"
	"github.com/ZerGo0/editor/internal/settings"
)

func (w *Workspace) OpenFile(path string, preview, focus bool) {
	w.openIn(w.active, path, preview, focus)
}

func (w *Workspace) openIn(g *layout.Group, path string, preview, focus bool) *layout.Tab {
	preview = preview && w.settings.Bool(settings.EnablePreview)
	replaced := g.PreviewTab()
	t := g.Open(path, preview, w.newID())
	if replaced != nil && replaced != t && g.Index(replaced) < 0 {
		w.rememberViewState(replaced)
	}
	w.active = g
	w.touchRecent(path)
	if focus {
		w.focusTab.Set(t)
	}
	w.dropUnused()
	w.layoutChanged()
	return t
}

func (w *Workspace) activate(g *layout.Group, t *layout.Tab) {
	if i := g.Index(t); i >= 0 {
		g.Active = i
	}
	w.active = g
	w.focusTab.Set(t)
	w.touchRecent(t.Path)
	w.layoutChanged()
}

func (w *Workspace) CloseActiveTab() {
	if t := w.active.ActiveTab(); t != nil {
		w.requestClose(w.active, []*layout.Tab{t})
	}
}

func (w *Workspace) requestClose(g *layout.Group, tabs []*layout.Tab) {
	dirty := w.unsavedOnlyIn(tabs)
	if len(dirty) == 0 || w.win == nil {
		w.removeTabs(g, tabs)
		return
	}
	names := make([]string, len(dirty))
	for i, d := range dirty {
		names[i] = w.tabTitle(d.Path)
	}
	applog.Go(func() {
		choice := askSave(w.win, names)
		w.update(func() {
			switch choice {
			case choiceSave:
				w.saveThen(dirty, func() { w.removeTabs(g, tabs) })
			case choiceDiscard:
				w.removeTabs(g, tabs)
			}
		})
	})
}

func (w *Workspace) unsavedOnlyIn(closing []*layout.Tab) []*document.Document {
	staying := map[string]bool{}
	for _, t := range w.tabs() {
		if !slices.Contains(closing, t) {
			staying[t.Path] = true
		}
	}
	var out []*document.Document
	seen := map[string]bool{}
	for _, t := range closing {
		d := w.doc(t.Path)
		if d == nil || !d.Modified() || staying[t.Path] || seen[t.Path] {
			continue
		}
		seen[t.Path] = true
		out = append(out, d)
	}
	return out
}

func (w *Workspace) removeTabs(g *layout.Group, tabs []*layout.Tab) {
	w.rememberClosed(tabs)
	active := g.ActiveTab()
	for _, t := range tabs {
		g.Close(g.Index(t))
	}
	if slices.Contains(tabs, active) && len(g.Tabs) > 0 {
		g.Active = w.mruTab(g)
	}
	if len(g.Tabs) == 0 && w.layout.Remove(g) && w.active == g {
		w.active = w.layout.Groups()[0]
	}
	if t := w.active.ActiveTab(); t != nil {
		w.focusTab.Set(t)
	}
	w.dropUnused()
	w.layoutChanged()
}

func unpinned(tabs []*layout.Tab, keep func(t *layout.Tab) bool) []*layout.Tab {
	return slices.DeleteFunc(slices.Clone(tabs), func(t *layout.Tab) bool { return t.Pinned || keep != nil && keep(t) })
}

func (w *Workspace) closeOthers(g *layout.Group, keep *layout.Tab) {
	w.requestClose(g, unpinned(g.Tabs, func(t *layout.Tab) bool { return t == keep }))
}

func (w *Workspace) closeToRight(g *layout.Group, from *layout.Tab) {
	w.requestClose(g, unpinned(g.Tabs[g.Index(from)+1:], nil))
}

func (w *Workspace) closeSaved(g *layout.Group) {
	w.requestClose(g, unpinned(g.Tabs, func(t *layout.Tab) bool {
		d := w.doc(t.Path)
		return d != nil && d.Modified()
	}))
}

func (w *Workspace) closeAll(g *layout.Group) {
	w.requestClose(g, unpinned(g.Tabs, nil))
}

func (w *Workspace) UnpinActive() {
	w.pinActive(func(*layout.Tab) bool { return false })
}

func (w *Workspace) TogglePinActive() {
	w.pinActive(func(t *layout.Tab) bool { return !t.Pinned })
}

func (w *Workspace) pinActive(pinned func(*layout.Tab) bool) {
	if t := w.active.ActiveTab(); t != nil {
		w.active.SetPinned(t, pinned(t))
		w.layoutChanged()
	}
}

func (w *Workspace) OpenEditorAtIndex(i int) {
	if g := w.active; i >= 0 && i < len(g.Tabs) {
		w.activate(g, g.Tabs[i])
	}
}

func (w *Workspace) LastEditorInGroup() {
	w.OpenEditorAtIndex(len(w.active.Tabs) - 1)
}

func (w *Workspace) CycleTab(delta int) {
	w.active.Cycle(delta)
	w.focusTab.Set(w.active.ActiveTab())
	w.layoutChanged()
}

func (w *Workspace) ToggleSidebar() {
	w.sidebarHidden.Update(func(hidden bool) bool { return !hidden })
}

func (w *Workspace) CloseSidebar() {
	w.sidebarHidden.Set(true)
}
