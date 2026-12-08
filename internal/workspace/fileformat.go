package workspace

import (
	"strconv"

	"github.com/ZerGo0/editor/internal/layout"
	"github.com/ZerGo0/editor/internal/palette"
	"github.com/egoist/mygo/ui"
	"github.com/egoist/mygo/ui/editor"
)

const (
	defaultTabSize    = 4
	plainTextName     = "Plain Text"
	languagePickTitle = "Select Language Mode"
	lineFeed          = "\n"
	carriageReturnLF  = "\r\n"
)

var tabSizes = []int{2, 4, 8}

type indentOverride struct {
	tabs bool
	size int
}

type languagePick struct {
	lang *editor.Language
}

func (w *Workspace) applyOverrides(st *editor.State, path string) {
	o, ok := w.indents[path]
	if !ok {
		return
	}
	st.TabSize, st.Indent = o.size, editor.IndentSpaces
	if o.tabs {
		st.Indent = editor.IndentTabs
	}
}

func effectiveIndent(st *editor.State) indentOverride {
	lang := st.Buffer.Language()
	size := st.TabSize
	if size <= 0 && lang != nil {
		size = lang.TabSize
	}
	if size <= 0 {
		size = defaultTabSize
	}
	tabs := st.Indent == editor.IndentTabs || st.Indent == editor.IndentAuto && lang != nil && lang.HardTabs
	return indentOverride{tabs: tabs, size: size}
}

func indentLabel(o indentOverride) string {
	if o.tabs {
		return "Tab Size: " + strconv.Itoa(o.size)
	}
	return "Spaces: " + strconv.Itoa(o.size)
}

func (w *Workspace) indentMenu(m *ui.Menu, tab *layout.Tab) {
	cur := effectiveIndent(tab.Editor)
	set := func(o indentOverride) {
		w.indents[tab.Path] = o
		w.focusTab = tab
	}
	m.Item("Indent Using Spaces").Radio(!cur.tabs).OnClick(func() {
		set(indentOverride{tabs: false, size: cur.size})
	})
	m.Item("Indent Using Tabs").Radio(cur.tabs).OnClick(func() {
		set(indentOverride{tabs: true, size: cur.size})
	})
	m.Separator()
	for _, n := range tabSizes {
		m.Item("Tab Size: " + strconv.Itoa(n)).Radio(cur.size == n).OnClick(func() {
			set(indentOverride{tabs: cur.tabs, size: n})
		})
	}
	if _, ok := w.indents[tab.Path]; ok {
		m.Separator()
		// TODO(mygo 1.0): this handler changes w.focusTab, which the view now reads once: keep it in a signal (ui.NewSignal) and give the elements showing it the signal or a function
		m.Item("Reset to Settings").OnClick(func() {
			delete(w.indents, tab.Path)
			w.focusTab = tab
		})
	}
}

func (w *Workspace) lineEndingMenu(m *ui.Menu, tab *layout.Tab) {
	buf := tab.Editor.Buffer
	cur := buf.LineEnding()
	for _, end := range []string{lineFeed, carriageReturnLF} {
		// TODO(mygo 1.0): Chosen() is gone: run the code in .OnClick(func() { … })
		if m.Item(lineEndingNames[end]).Radio(cur == end).Disabled(tab.Editor.ReadOnly).Chosen() && cur != end {
			buf.SetLineEnding(end)
			w.focusTab = tab
		}
	}
}

func (w *Workspace) ChangeLanguage() {
	t := w.active.ActiveTab()
	if t == nil || t.Editor == nil {
		return
	}
	cur := t.Editor.Buffer.Language()
	items := []palette.Item{{Label: plainTextName, Value: languagePick{}}}
	for _, l := range editor.Languages() {
		item := palette.Item{Label: l.Name, Value: languagePick{lang: l}}
		if l == cur {
			item.Detail = "Current"
		}
		items = append(items, item)
	}
	w.palette.Show(palette.Mode{
		Label:       languagePickTitle,
		Placeholder: "Select a language mode",
		Search:      palette.Static(items),
		Accept:      func(it palette.Item) { w.setLanguage(it.Value.(languagePick)) },
	})
}

func (w *Workspace) setLanguage(pick languagePick) {
	t := w.active.ActiveTab()
	if t == nil || t.Editor == nil {
		return
	}
	t.Editor.Buffer.SetLanguage(pick.lang)
	if e := w.insights.problems[t.Path]; e != nil {
		e.items = nil
	}
	w.focusTab = t
}
