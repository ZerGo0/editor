package workspace

import (
	"github.com/ZerGo0/editor/internal/layout"
	"github.com/egoist/mygo/ui"
	"github.com/egoist/mygo/ui/editor"
)

type cursorMemo struct {
	pos  editor.Pos
	sels []editor.Selection
}

func (w *Workspace) trackCursor(tab *layout.Tab) {
	st := tab.Editor
	settleEditor(st)
	if w.cursors == nil {
		w.cursors = map[*layout.Tab]cursorMemo{}
	}
	ui.WatchFunc(func() cursorMemo { return cursorMemo{st.CursorPos(), st.Selections()} },
		func(m, _ cursorMemo) { w.cursors[tab] = m }, nil)
	ui.OnCleanup(func() { delete(w.cursors, tab) })
}

func settleEditor(st *editor.State) {
	mounted := ui.NewSignal(true)
	ui.Watch(mounted.Get, func(bool, bool) { st.Refresh() })
}

func (w *Workspace) cursorOf(tab *layout.Tab) (editor.Pos, []editor.Selection) {
	if m, ok := w.cursors[tab]; ok {
		return m.pos, m.sels
	}
	return tab.Editor.CursorPos(), tab.Editor.Selections()
}
