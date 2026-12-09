package workspace

import (
	"os/exec"
	"slices"
	"strings"

	"github.com/ZerGo0/editor/internal/applog"
	"github.com/ZerGo0/editor/internal/design/action"
	"github.com/ZerGo0/editor/internal/design/feedback"
	"github.com/ZerGo0/editor/internal/design/list"
	"github.com/ZerGo0/editor/internal/design/pane"
	"github.com/ZerGo0/editor/internal/design/token"
	"github.com/ZerGo0/editor/internal/desktop"
	"github.com/ZerGo0/editor/internal/fsutil"
	"github.com/ZerGo0/editor/internal/icons"
	"github.com/ZerGo0/editor/internal/layout"
	"github.com/ZerGo0/editor/internal/workspace/tablabel"
	s "github.com/egoist/mygo/style"
	"github.com/egoist/mygo/ui"
)

const (
	terminalApp      = "Terminal"
	sideBarLabel     = "Primary Side Bar"
	openEditorsTitle = "Open Editors"
	openEditorsPane  = "openEditors"
	foldersPane      = "folders"
	explorerSizesKey = "workbench.explorer.sizes"
	githubSizesKey   = "workbench.github.sizes"
	unsavedLabel     = "Unsaved changes"
	noOpenEditor     = 0
)

func (w *Workspace) sidebar() {
	p := token.Of()
	side := ui.Column().Style(s.Width(s.Fill), s.Height(s.Fill), s.Background(p.Layer.SideBar), s.BorderColor(p.Border.Default), s.BorderWidth(0, token.BorderWidth.Px(), 0, 0)).
		Role(ui.RoleRegion).Label(sideBarLabel)
	w.trackFocus(side, &w.focus.side, w.focus.sideIn)
	hovered := ui.NewSignal(false)
	side.OnHover(func(in bool) { hovered.Set(in) })
	side.Children(func() {
		w.activityBar(func() bool { return hovered.Get() || w.focus.sideIn.Get() })
		ui.DynamicOn(w.tools.side.Get, func(id string) {
			v := findView(w.tools.sideViews, id)
			if v == nil {
				return
			}
			ui.Column().Key("view-"+v.id).Style(s.Grow(1), s.Width(s.Fill), s.MinHeight(0)).Role(ui.RoleRegion).Label(v.title).Children(v.view)
		})
	})
}

func (w *Workspace) explorerView() {
	ui.Watch(func() string { return w.activeTabPath(w.active) }, func(path, _ string) { w.autoReveal(path) })
	pane.Stack(&w.explorerPanes, []pane.Pane{
		{ID: openEditorsPane, Title: openEditorsTitle, Actions: w.openEditorsActions, Body: w.openEditorsView},
		{ID: foldersPane, Title: w.Name, Actions: w.explorerActions, Body: func() { w.tree.View(filetreeHandlers(w)) }},
	})
}

func (w *Workspace) explorerActions() {
	w.iconButton(icons.FileAdd, "New File...", "explorer.newFile", nil, w.NewFile)
	w.iconButton(icons.FolderAdd, "New Folder...", "explorer.newFolder", nil, w.NewFolder)
	w.iconButton(icons.Refresh, "Refresh Explorer", "", nil, w.RefreshExplorer)
	w.iconButton(icons.CollapseAll, "Collapse Folders in Explorer", "", nil, w.tree.CollapseAll)
}

func (w *Workspace) autoReveal(path string) {
	if path == "" || path == w.tools.revealed {
		return
	}
	w.tools.revealed = path
	if onDisk(path) && fsutil.Within(w.Root, path) {
		w.tree.Reveal(path)
	}
}

type openEditor struct {
	group *layout.Group
	tab   *layout.Tab
}

func (w *Workspace) openEditors() []openEditor {
	w.activity.Get()
	var out []openEditor
	for _, g := range w.layout.Groups() {
		for _, t := range g.Tabs {
			out = append(out, openEditor{g, t})
		}
	}
	return out
}

func (w *Workspace) openEditorsActions() {
	w.iconButton(icons.Check, "Save All", "workbench.action.files.saveAll", nil, w.SaveAll)
	w.iconButton(icons.ClearAll, "Close All Editors", "workbench.action.closeAllEditors", nil, w.CloseAllEditors)
}

func (w *Workspace) openEditorsView() {
	selected := w.tools.openSel
	var l *ui.ListElement[openEditor, int]
	l = list.View(w.openEditors, func(e openEditor) int { return e.tab.ID }, list.ViewOptions[openEditor, int]{
		Label: openEditorsTitle, Select: selected,
		RowLabel: func(e openEditor) string { return w.tabTitle(e.tab.Path) },
		Empty: func() {
			feedback.Empty(feedback.EmptyOptions{Message: watermarkLabel})
		}}, w.openEditorItem)
	ui.Watch(func() int {
		w.trackLayout()
		if t := w.active.ActiveTab(); t != nil && !l.FocusWithin() {
			return t.ID
		}
		return noOpenEditor
	}, func(id, _ int) {
		if id != noOpenEditor {
			selected.Set(id)
		}
	})
	l.OnActivate(func(e openEditor) { w.activate(e.group, e.tab) })
	l.Element.OnKey(func(ev ui.KeyEvent) bool {
		closing := ev.Mods == 0 && (ev.Key == ui.KeyBackspace || ev.Key == ui.KeyDelete) || ev.Mods == ui.Cmd && ev.Key == ui.KeyBackspace
		if !closing {
			return false
		}
		entries := w.openEditors()
		i := slices.IndexFunc(entries, func(e openEditor) bool { return e.tab.ID == selected.Peek() })
		if i < 0 {
			return false
		}
		w.requestClose(entries[i].group, []*layout.Tab{entries[i].tab})
		w.focusTab.Set(nil)
		if next := i + 1; next < len(entries) {
			selected.Set(entries[next].tab.ID)
		} else if i > 0 {
			selected.Set(entries[i-1].tab.ID)
		}
		return true
	})
}

func (w *Workspace) openEditorItem(e openEditor) list.Item {
	labels := w.tabLabels()
	name := w.tabTitle(e.tab.Path)
	path := e.tab.Path
	closeTab := func() { w.requestClose(e.group, []*layout.Tab{e.tab}) }
	it := list.Item{
		Label:       tablabel.LTR(name),
		Description: labels[e.tab.Path],
		Leading:     func() { w.tabIcon(e.tab.Path) },
		Tooltip:     w.tabTooltip(e.tab.Path),
		OnClick:     func() { w.activate(e.group, e.tab) },
		OnAuxClick:  closeTab,
		Menu:        func(m *ui.Menu) { w.tabMenu(m, e.group, e.tab) },
		Actions: func() {
			action.IconButton(icons.Close, "Close "+name, action.IconOptions{ID: "close-open-editor", Tooltip: "Close"}).OnClick(closeTab)
		},
	}
	it.Trailing = func() {
		ui.Show(func() bool {
			w.trackLayout()
			d := w.doc(path)
			return d != nil && d.Modified()
		}, func() {
			ui.Box().Style(s.Width(token.DirtyDotSize.Px()), s.Height(token.DirtyDotSize.Px()), s.Radius(token.RadiusPill.Px()), s.Background(token.Of().Text.Primary)).Label(unsavedLabel)
		})
	}
	return it
}

func (w *Workspace) RefreshExplorer() {
	w.tree.InvalidateAll()
	w.refreshIgnored()
}

func (w *Workspace) pathItems(m *ui.Menu, paths ...string) {
	action.Item(m, "Copy Path", w.commandOptions(copyPathID)).OnClick(func() { w.copyPaths(paths, false) })
	action.Item(m, "Copy Relative Path", w.commandOptions(copyRelativePathID)).OnClick(func() { w.copyPaths(paths, true) })
}

func (w *Workspace) copyPaths(paths []string, relative bool) {
	out := slices.Clone(paths)
	if relative {
		for i, p := range out {
			out[i] = w.rel(p)
		}
	}
	desktop.WriteText(strings.Join(out, "\n"))
}

func (w *Workspace) RevealInExplorer(p string) {
	if fsutil.Within(w.Root, p) {
		w.ShowSideView(ExplorerView)
		w.tree.Reveal(p)
		w.tree.Focus()
	}
}

func (w *Workspace) revealInFinder(p string) {
	desktop.ShowItemInFolder(p)
}

func (w *Workspace) openInTerminal(dir string) {
	applog.Go(func() {
		if out, err := exec.Command("open", "-a", terminalApp, dir).CombinedOutput(); err != nil {
			w.showError("Cannot open Terminal", errorWithOutput(err, out))
		}
	})
}
