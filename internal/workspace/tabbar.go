package workspace

import (
	"slices"

	"github.com/ZerGo0/editor/internal/design/action"
	"github.com/ZerGo0/editor/internal/design/chrome"
	"github.com/ZerGo0/editor/internal/design/token"
	"github.com/ZerGo0/editor/internal/fsutil"
	"github.com/ZerGo0/editor/internal/icons"
	"github.com/ZerGo0/editor/internal/layout"
	"github.com/ZerGo0/editor/internal/viewer"
	"github.com/ZerGo0/editor/internal/workspace/tablabel"
	s "github.com/egoist/mygo/style"
	"github.com/egoist/mygo/ui"
)

const (
	tabStripLabel    = "Editor Tabs"
	moreActionsLabel = "More Actions..."
	previewToSideID  = "markdown.showPreviewToSide"
)

func (w *Workspace) tabLabels() map[string]string {
	var paths []string
	for _, t := range w.tabs() {
		if onDisk(t.Path) {
			paths = append(paths, t.Path)
		}
	}
	return tablabel.Describe(paths)
}

func (w *Workspace) tabTooltip(p string) string {
	if onDisk(p) {
		return fsutil.DisplayPath(p)
	}
	return w.tabTitle(p)
}

func (w *Workspace) tabBar(g *layout.Group) {
	tabs := slices.Clone(g.Tabs)
	labels := w.tabLabels()
	items := make([]chrome.Tab, len(tabs))
	for i, t := range tabs {
		d := w.doc(t.Path)
		items[i] = chrome.Tab{Label: tablabel.LTR(w.tabTitle(t.Path)), Description: labels[t.Path], Tooltip: w.tabTooltip(t.Path),
			Leading: func() { w.tabIcon(t.Path) }, Dirty: d != nil && d.Modified(), Preview: t.Preview, Pinned: t.Pinned,
			ReadOnly: d != nil && d.ReadOnly, Deleted: w.deleted(t.Path)}
	}
	selected := g.Active
	closeTab := func(i int) { w.requestClose(g, []*layout.Tab{tabs[i]}) }
	chrome.TabStrip(&selected, items, chrome.TabStripOptions{
		Label:              tabStripLabel,
		OnSelect:           func(i int) { w.activate(g, tabs[i]) },
		OnClose:            closeTab,
		OnAuxClick:         closeTab,
		OnUnpin:            func(i int) { g.SetPinned(tabs[i], false) },
		OnDoubleClick:      func(i int) { tabs[i].Preview = false },
		Menu:               func(i int, m *ui.Menu) { w.tabMenu(m, g, tabs[i]) },
		Drag:               func(i int) any { return tabDrag{g, tabs[i]} },
		Drop:               func(at int, el ui.Element) chrome.DropMark { return w.tabStripDrop(el, g, at) },
		EmptyMenu:          func(m *ui.Menu) { w.groupMenu(m, g) },
		OnEmptyDoubleClick: func() { w.active = g; w.NewUntitled() },
		Actions:            func() { w.editorActions(g) },
	})
}

func (w *Workspace) editorActions(g *layout.Group) {
	tab := g.ActiveTab()
	if tab != nil && !isVirtual(tab.Path) && previewable(tab.Path) {
		if action.IconButton(icons.Preview, previewToSideLabel, action.IconOptions{Keys: w.keyLabel(previewToSideID)}).Clicked() {
			w.activate(g, tab)
			w.OpenPreviewToSide()
		}
	}
	if tab != nil && w.git != nil && onDisk(tab.Path) {
		w.git.EditorTitleActions(tab.Path)
	}
	if action.IconButton(icons.Split, splitRightLabel, action.IconOptions{Keys: w.keyLabel(splitRightID), ID: "split-group"}).Clicked() {
		w.active = g
		w.SplitEditor(layout.Right)
	}
	action.MenuIconButton(icons.More, moreActionsLabel, action.IconOptions{}, func(m *ui.Menu) { w.groupMenu(m, g) })
}

func (w *Workspace) tabIcon(p string) {
	if !isVirtual(p) {
		icons.FileIcon(w.tabTitle(p), false, false, token.IconSize.Px())
		return
	}
	svg := icons.File
	if v, ok := w.virtual[p]; ok && v.icon != nil {
		svg = v.icon
	}
	if p == SettingsTab || p == KeybindingsTab {
		svg = icons.Settings
	}
	// TODO(mygo 1.0): .Size(token.IconSize.Px()) became an attribute of a style made once, as the view runs once: if it changes, give the attribute a signal or a function reading signals, s.Width(func() … {…}), s.Height(func() … {…}), or the style s.Dynamic(func() s.Attr {…})
	// TODO(mygo 1.0): .TextColor(token.Of().Icon) became an attribute of a style made once, as the view runs once: if it changes, give the attribute a signal or a function reading signals, s.TextColor(func() … {…}), or the style s.Dynamic(func() s.Attr {…})
	ui.Icon(svg).Style(s.Width(token.IconSize.Px()), s.Height(token.IconSize.Px()), s.TextColor(token.Of().Icon), s.NoShrink(true)).AccessHidden(true)
}

func (w *Workspace) tabMenu(m *ui.Menu, g *layout.Group, tab *layout.Tab) {
	m.Item("Close").Shortcut(ui.Cmd, ui.KeyW).OnClick(func() {
		w.requestClose(g, []*layout.Tab{tab})
	})
	m.Item("Close Others").Disabled(len(g.Tabs) < 2).OnClick(func() {
		w.closeOthers(g, tab)
	})
	m.Item("Close to the Right").Disabled(g.Index(tab) == len(g.Tabs)-1).OnClick(func() {
		w.closeToRight(g, tab)
	})
	m.Item("Close Saved").OnClick(func() {
		w.closeSaved(g)
	})
	m.Item("Close All").OnClick(func() {
		w.closeAll(g)
	})
	if onDisk(tab.Path) {
		m.Separator()
		w.pathItems(m, tab.Path)
		m.Separator()
		m.Item("Reveal in Finder").OnClick(func() {
			w.revealInFinder(tab.Path)
		})
		m.Item("Reveal in Explorer View").Disabled(!fsutil.Within(w.Root, tab.Path)).OnClick(func() {
			w.activate(g, tab)
			w.RevealInSidebar()
		})
	}
	m.Separator()
	// TODO(mygo 1.0): this handler changes tab.Preview, which the view now reads once: keep it in a signal (ui.NewSignal) and give the elements showing it the signal or a function
	m.Item("Keep Open").Disabled(!tab.Preview).OnClick(func() {
		tab.Preview = false
	})
	pin := "Pin"
	if tab.Pinned {
		pin = "Unpin"
	}
	m.Item(pin).OnClick(func() {
		g.SetPinned(tab, !tab.Pinned)
	})
	m.Separator()
	m.Item("Split Right").OnClick(func() {
		w.activate(g, tab)
		w.SplitEditor(layout.Right)
	})
	m.Item("Split Down").OnClick(func() {
		w.activate(g, tab)
		w.SplitEditor(layout.Down)
	})
}

func (w *Workspace) groupMenu(m *ui.Menu, g *layout.Group) {
	w.commandItem(m, "New Text File", "workbench.action.files.newUntitledFile")
	m.Separator()
	w.commandItem(m, "Reopen Closed Editor", "workbench.action.reopenClosedEditor")
	m.Separator()
	m.Item("Close Saved").Disabled(len(g.Tabs) == 0).OnClick(func() {
		w.closeSaved(g)
	})
	m.Item("Close All").Disabled(len(g.Tabs) == 0).OnClick(func() {
		w.closeAll(g)
	})
	m.Separator()
	// TODO(mygo 1.0): this handler changes w.active, which the view now reads once: keep it in a signal (ui.NewSignal) and give the elements showing it the signal or a function
	m.Item("Split Right").Disabled(g.ActiveTab() == nil).OnClick(func() {
		w.active = g
		w.SplitEditor(layout.Right)
	})
	m.Item("Split Down").Disabled(g.ActiveTab() == nil).OnClick(func() {
		w.active = g
		w.SplitEditor(layout.Down)
	})
}

func previewable(p string) bool {
	return viewer.Detect(p, nil).Previewable()
}
