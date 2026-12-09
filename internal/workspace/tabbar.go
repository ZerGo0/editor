package workspace

import (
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

func tabAt(g *layout.Group, i int) *layout.Tab {
	if i < 0 || i >= len(g.Tabs) {
		return nil
	}
	return g.Tabs[i]
}

func (w *Workspace) tabItems(g *layout.Group) []chrome.Tab {
	w.activity.Get()
	labels := w.tabLabels()
	items := make([]chrome.Tab, len(g.Tabs))
	for i, t := range g.Tabs {
		path := t.Path
		d := w.doc(path)
		items[i] = chrome.Tab{Label: tablabel.LTR(w.tabTitle(path)), Description: labels[path], Tooltip: w.tabTooltip(path),
			Leading: func() { w.tabIcon(path) }, Dirty: d != nil && d.Modified(), Preview: t.Preview, Pinned: t.Pinned,
			ReadOnly: d != nil && d.ReadOnly, Deleted: w.deleted(path)}
	}
	return items
}

func (w *Workspace) tabBar(g *layout.Group) {
	selected := ui.NewSignal(g.Active)
	ui.Watch(func() int {
		w.trackLayout()
		return g.Active
	}, func(i, _ int) { selected.Set(i) })
	closeTab := func(i int) {
		if t := tabAt(g, i); t != nil {
			w.requestClose(g, []*layout.Tab{t})
		}
	}
	chrome.TabStrip(selected, func() []chrome.Tab { return w.tabItems(g) }, chrome.TabStripOptions{
		Label: tabStripLabel,
		OnSelect: func(i int) {
			if t := tabAt(g, i); t != nil {
				w.activate(g, t)
			}
		},
		OnClose:    closeTab,
		OnAuxClick: closeTab,
		OnUnpin: func(i int) {
			if t := tabAt(g, i); t != nil {
				g.SetPinned(t, false)
				w.layoutChanged()
			}
		},
		OnDoubleClick: func(i int) {
			if t := tabAt(g, i); t != nil {
				t.Preview = false
				w.layoutChanged()
			}
		},
		Menu: func(i int, m *ui.Menu) {
			if t := tabAt(g, i); t != nil {
				w.tabMenu(m, g, t)
			}
		},
		Drag: func(i int) any {
			if t := tabAt(g, i); t != nil {
				return tabDrag{g, t}
			}
			return nil
		},
		Drop:               func(at int, el ui.Element) func() chrome.DropMark { return w.tabStripDrop(el, g, at) },
		EmptyMenu:          func(m *ui.Menu) { w.groupMenu(m, g) },
		OnEmptyDoubleClick: func() { w.setActive(g); w.NewUntitled() },
		Actions:            func() { w.editorActions(g) },
	})
}

func (w *Workspace) activeTabPath(g *layout.Group) string {
	w.trackLayout()
	if t := g.ActiveTab(); t != nil {
		return t.Path
	}
	return ""
}

func (w *Workspace) editorActions(g *layout.Group) {
	ui.DynamicOn(func() string { return w.activeTabPath(g) }, func(path string) {
		if path != "" && !isVirtual(path) && previewable(path) {
			w.iconButton(icons.Preview, previewToSideLabel, previewToSideID, nil, func() {
				if t := g.ActiveTab(); t != nil {
					w.activate(g, t)
					w.OpenPreviewToSide()
				}
			})
		}
		if path != "" && w.git != nil && onDisk(path) {
			w.git.EditorTitleActions(path)
		}
	})
	w.iconButton(icons.Split, splitRightLabel, splitRightID, nil, func() {
		w.setActive(g)
		w.SplitEditor(layout.Right)
	})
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
	m.Item("Keep Open").Disabled(!tab.Preview).OnClick(func() {
		tab.Preview = false
		w.layoutChanged()
	})
	pin := "Pin"
	if tab.Pinned {
		pin = "Unpin"
	}
	m.Item(pin).OnClick(func() {
		g.SetPinned(tab, !tab.Pinned)
		w.layoutChanged()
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
	m.Item("Split Right").Disabled(g.ActiveTab() == nil).OnClick(func() {
		w.setActive(g)
		w.SplitEditor(layout.Right)
	})
	m.Item("Split Down").Disabled(g.ActiveTab() == nil).OnClick(func() {
		w.setActive(g)
		w.SplitEditor(layout.Down)
	})
}

func previewable(p string) bool {
	return viewer.Detect(p, nil).Previewable()
}
