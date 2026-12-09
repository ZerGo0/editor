package workspace

import (
	"github.com/ZerGo0/editor/internal/settings"
	"github.com/egoist/mygo/ui/editor"
)

func (w *Workspace) wrapping(diff bool, path string) (on bool, column int) {
	if tab := w.diffTab(); diff && tab != "" {
		if override, ok := w.wrapOverrides[tab]; ok {
			return override, 0
		}
	}
	s := w.settings
	mode := s.String(settings.WordWrap)
	if diff {
		if m := s.String(settings.DiffWordWrap); m != settings.WrapInherit {
			mode = m
		}
	}
	if override, ok := w.wrapOverrides[path]; ok {
		return override, 0
	}
	if mode == settings.WrapColumn || mode == settings.WrapBounded {
		column = s.Int(settings.WordWrapColumn)
	}
	return mode != settings.WrapOff, column
}

func (w *Workspace) diffTab() string {
	if w.mountTab != "" {
		return w.mountTab
	}
	if t := w.active.ActiveTab(); t != nil && isVirtual(t.Path) {
		return t.Path
	}
	return ""
}

func (w *Workspace) wrapTarget() (path string, diff bool) {
	t := w.active.ActiveTab()
	switch {
	case t == nil:
		return "", false
	case t.Editor != nil:
		return t.Path, false
	case isVirtual(t.Path):
		return t.Path, true
	}
	return "", false
}

func (w *Workspace) ToggleWordWrap() {
	path, diff := w.wrapTarget()
	if path == "" {
		return
	}
	if _, ok := w.wrapOverrides[path]; ok {
		delete(w.wrapOverrides, path)
	} else {
		on, _ := w.wrapping(diff, path)
		if w.wrapOverrides == nil {
			w.wrapOverrides = map[string]bool{}
		}
		w.wrapOverrides[path] = !on
	}
	if t := w.active.ActiveTab(); t != nil && t.Editor != nil && !diff {
		w.applyWrapping(t.Editor, path)
		t.Editor.Refresh()
		t.Editor.SetSelections(t.Editor.Selections()...)
	} else {
		w.configChanged()
	}
	w.layoutChanged()
}

func (w *Workspace) dropUnusedWrapping(open map[string]bool) {
	for path := range w.wrapOverrides {
		if !open[path] {
			delete(w.wrapOverrides, path)
		}
	}
}

func (w *Workspace) applyWrapping(st *editor.State, path string) {
	st.SoftWrap, st.WrapColumn = w.wrapping(false, path)
}
