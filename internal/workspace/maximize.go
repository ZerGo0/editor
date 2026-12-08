package workspace

import (
	"slices"

	"github.com/ZerGo0/editor/internal/layout"
)

type hiddenParts struct {
	sidebar, panel bool
}

func (w *Workspace) maximizedGroup() *layout.Group {
	if w.maxGroup != nil && (w.maxGroup != w.active || !slices.Contains(w.layout.Groups(), w.maxGroup)) {
		w.maxGroup = nil
	}
	return w.maxGroup
}

func (w *Workspace) ToggleMaximizeEditorGroup() {
	switch {
	case w.maximizedGroup() != nil:
		w.maxGroup = nil
	case len(w.layout.Groups()) > 1:
		w.maxGroup = w.active
	}
	w.focusTab.Set(w.active.ActiveTab())
	w.layoutChanged()
}

func (w *Workspace) ToggleHideToolWindows() {
	sidebarShown, panelShown := !w.sidebarHidden.Peek(), w.panelOpen()
	if sidebarShown || panelShown {
		w.hidden = &hiddenParts{sidebar: sidebarShown, panel: panelShown}
		w.sidebarHidden.Set(true)
		w.tools.panelHidden.Set(true)
		if len(w.layout.Groups()) > 1 {
			w.maxGroup = w.active
		}
	} else if h := w.hidden; h != nil {
		w.sidebarHidden.Set(!h.sidebar)
		w.tools.panelHidden.Set(!h.panel)
		w.maxGroup = nil
		w.hidden = nil
	}
	w.focusTab.Set(w.active.ActiveTab())
	w.layoutChanged()
}
