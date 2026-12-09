package workspace

import (
	"github.com/ZerGo0/editor/internal/layout"
	"github.com/egoist/mygo/ui"
)

type ViewState struct {
	Project    bool
	Editor     bool
	TextEditor bool
	OnDisk     bool
	Git        bool
	Sidebar    bool
	Panel      bool
	Back       bool
	Forward    bool
	WordWrap   bool
}

func (w *Workspace) ViewState() ViewState {
	path, diff := w.wrapTarget()
	wrap, _ := w.wrapping(diff, path)
	s := ViewState{
		Project:  true,
		Git:      ui.Untrack(w.gitReady),
		Sidebar:  !w.sidebarHidden.Peek(),
		Panel:    w.panelOpen(),
		Back:     w.canNavigate(true),
		Forward:  w.canNavigate(false),
		WordWrap: wrap,
	}
	if t := w.active.ActiveTab(); t != nil {
		s.Editor, s.TextEditor, s.OnDisk = true, t.Editor != nil || w.editorComing(t), onDisk(t.Path)
	}
	return s
}

func (w *Workspace) gitReady() bool {
	return w.git != nil && w.git.Ready()
}

func (w *Workspace) editorComing(t *layout.Tab) bool {
	if _, ok := w.virtual[t.Path]; ok || isVirtual(t.Path) {
		return false
	}
	e := w.docs[t.Path]
	if e == nil || e.loading {
		return true
	}
	return e.err == nil && !e.kind.ReplacesEditor() && e.doc.Large == nil && e.doc.Editable()
}

func (w *Workspace) publishViewState() {
	state := w.ViewState()
	if state == w.viewState {
		return
	}
	w.viewState = state
	if w.OnViewState != nil {
		w.OnViewState(state)
	}
}
