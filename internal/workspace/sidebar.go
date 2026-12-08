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
	"github.com/ZerGo0/editor/internal/fsutil"
	"github.com/ZerGo0/editor/internal/icons"
	"github.com/ZerGo0/editor/internal/layout"
	"github.com/ZerGo0/editor/internal/workspace/tablabel"
	"github.com/egoist/mygo"
	"github.com/egoist/mygo/style"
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
)

func (w *Workspace) sidebar() {
	p := token.Of()
	// TODO(mygo 1.0): .Background(p.Layer.SideBar) became an attribute of a style made once, as the view runs once: if it changes, give the attribute a signal or a function reading signals, s.Background(func() … {…}), or the style s.Dynamic(func() s.Attr {…})
	// TODO(mygo 1.0): .BorderWidth(token.BorderWidth.Px()) became an attribute of a style made once, as the view runs once: if it changes, give the attribute a signal or a function reading signals, s.BorderWidth(func() … {…}), or the style s.Dynamic(func() s.Attr {…})
	// TODO(mygo 1.0): .BorderColor(p.Border.Default) became an attribute of a style made once, as the view runs once: if it changes, give the attribute a signal or a function reading signals, s.BorderColor(func() … {…}), or the style s.Dynamic(func() s.Attr {…})
	side := ui.Column().Style(style.Width(style.Fill), style.Height(style.Fill), style.Background(p.Layer.SideBar), style.BorderColor(p.Border.Default), style.BorderWidth(0, token.BorderWidth.Px(), 0, 0)).
		Role(ui.RoleRegion).Label(sideBarLabel)
	w.focus.side = side.FocusWithin()
	v := findView(w.tools.sideViews, w.tools.side)
	side.Children(func() {
		// TODO(mygo 1.0): Hovered() is gone: style the hover with s.Hover(…), or follow it with .OnHover(func(in bool) { … })
		w.activityBar(v, side.Hovered() || w.focus.side)
		if v == nil {
			return
		}
		ui.Column().Key("view-"+v.id).Style(style.Grow(1), style.Width(style.Fill), style.MinHeight(0)).Role(ui.RoleRegion).Label(v.title).Children(func() { v.view() })
	})
}

func (w *Workspace) explorerView() {
	w.autoReveal()
	s := &w.explorerPanes
	if s.Collapsed == nil {
		s.Collapsed = map[string]bool{}
	}
	s.Collapsed[openEditorsPane], s.Collapsed[foldersPane] = !w.tools.openEditors, w.tools.explorerCollapsed
	pane.Stack(s, []pane.Pane{
		{ID: openEditorsPane, Title: openEditorsTitle, Actions: w.openEditorsActions, Body: w.openEditorsView},
		{ID: foldersPane, Title: w.Name, Actions: w.explorerActions, Body: func() { w.tree.View(filetreeHandlers(w)) }},
	})
	w.tools.openEditors, w.tools.explorerCollapsed = !s.Collapsed[openEditorsPane], s.Collapsed[foldersPane]
}

func (w *Workspace) explorerActions() {
	w.iconButton(icons.FileAdd, "New File...", "explorer.newFile", false, w.NewFile)
	w.iconButton(icons.FolderAdd, "New Folder...", "explorer.newFolder", false, w.NewFolder)
	w.iconButton(icons.Refresh, "Refresh Explorer", "", false, w.RefreshExplorer)
	w.iconButton(icons.CollapseAll, "Collapse Folders in Explorer", "", false, w.tree.CollapseAll)
}

func (w *Workspace) autoReveal() {
	t := w.active.ActiveTab()
	if t == nil || t.Path == w.tools.revealed {
		return
	}
	w.tools.revealed = t.Path
	if onDisk(t.Path) && fsutil.Within(w.Root, t.Path) {
		w.tree.Reveal(t.Path)
	}
}

type openEditor struct {
	group *layout.Group
	tab   *layout.Tab
}

func (w *Workspace) openEditors() []openEditor {
	var out []openEditor
	for _, g := range w.layout.Groups() {
		for _, t := range g.Tabs {
			out = append(out, openEditor{g, t})
		}
	}
	return out
}

func (w *Workspace) openEditorsActions() {
	w.iconButton(icons.Check, "Save All", "workbench.action.files.saveAll", false, w.SaveAll)
	w.iconButton(icons.ClearAll, "Close All Editors", "workbench.action.closeAllEditors", false, w.CloseAllEditors)
}

func (w *Workspace) openEditorsView() {
	entries := w.openEditors()
	labels := w.tabLabels()
	w.tools.openList.Selected = &w.tools.openRow
	l := list.View(&w.tools.openList, len(entries), list.ViewOptions{Label: openEditorsTitle, RowLabel: func(i int) string { return w.tabTitle(entries[i].tab.Path) }, Empty: func() {
		feedback.Empty(feedback.EmptyOptions{Message: watermarkLabel})
	}}, func(i int) list.Item {
		e := entries[i]
		name := w.tabTitle(e.tab.Path)
		d := w.doc(e.tab.Path)
		dirty := d != nil && d.Modified()
		it := list.Item{
			Label:       tablabel.LTR(name),
			Description: labels[e.tab.Path],
			Leading:     func() { w.tabIcon(e.tab.Path) },
			Tooltip:     w.tabTooltip(e.tab.Path),
			OnClick:     func() { w.activate(e.group, e.tab) },
			OnAuxClick:  func() { w.requestClose(e.group, []*layout.Tab{e.tab}) },
			Menu:        func(m *ui.Menu) { w.tabMenu(m, e.group, e.tab) },
			Actions: func() {
				if action.IconButton(icons.Close, "Close "+name, action.IconOptions{ID: "close-open-editor", Tooltip: "Close"}).Clicked() {
					w.requestClose(e.group, []*layout.Tab{e.tab})
				}
			},
		}
		// TODO(mygo 1.0): this if runs once, as the view is made: if it depends on state, use ui.Show, ui.For or ui.Dynamic
		if dirty {
			it.Trailing = func() {
				// TODO(mygo 1.0): .Size(token.DirtyDotSize.Px()) became an attribute of a style made once, as the view runs once: if it changes, give the attribute a signal or a function reading signals, s.Width(func() … {…}), s.Height(func() … {…}), or the style s.Dynamic(func() s.Attr {…})
				// TODO(mygo 1.0): .Radius(token.RadiusPill.Px()) became an attribute of a style made once, as the view runs once: if it changes, give the attribute a signal or a function reading signals, s.Radius(func() … {…}), or the style s.Dynamic(func() s.Attr {…})
				// TODO(mygo 1.0): .Background(token.Of().Text.Primary) became an attribute of a style made once, as the view runs once: if it changes, give the attribute a signal or a function reading signals, s.Background(func() … {…}), or the style s.Dynamic(func() s.Attr {…})
				ui.Box().Style(style.Width(token.DirtyDotSize.Px()), style.Height(token.DirtyDotSize.Px()), style.Radius(token.RadiusPill.Px()), style.Background(token.Of().Text.Primary)).Label(unsavedLabel)
			}
		}
		return it
	})
	w.openEditorsKeys(l, entries)
}

func (w *Workspace) openEditorsKeys(l ui.Element, entries []openEditor) {
	c := ui.Current()
	if !l.FocusWithin() {
		active := slices.IndexFunc(entries, func(e openEditor) bool { return e.group == w.active && e.tab == w.active.ActiveTab() })
		if active != w.tools.openRow {
			w.tools.openRow = active
			// TODO(mygo 1.0): c.Invalidate is gone: change a signal, and what reads it updates (from a goroutine, in c.Post)
			c.Invalidate()
		}
		return
	}
	row := w.tools.openRow
	if row < 0 || row >= len(entries) {
		return
	}
	e := entries[row]
	// TODO(mygo 1.0): Submitted() is gone: run the code in .OnSubmit(func() { … })
	// TODO(mygo 1.0): an element's shortcuts are .OnShortcut(mods, key, fn) in 1.0, or .OnKey(func(ev ui.KeyEvent) bool { … }) returning whether it took the key; window-wide, ui.Shortcut(mods, key, fn)
	switch {
	case l.Submitted():
		w.activate(e.group, e.tab)
	case l.Shortcut(0, ui.KeyBackspace) || l.Shortcut(0, ui.KeyDelete) || l.Shortcut(ui.Cmd, ui.KeyBackspace):
		w.requestClose(e.group, []*layout.Tab{e.tab})
		w.focusTab = nil
		w.tools.openRow = min(row, len(entries)-2)
	}
}

func (w *Workspace) RefreshExplorer() {
	w.tree.InvalidateAll()
	w.refreshIgnored()
}

func (w *Workspace) pathItems(m *ui.Menu, paths ...string) {
	if action.Item(m, "Copy Path", w.commandOptions(copyPathID)).Chosen() {
		w.copyPaths(paths, false)
	}
	if action.Item(m, "Copy Relative Path", w.commandOptions(copyRelativePathID)).Chosen() {
		w.copyPaths(paths, true)
	}
}

func (w *Workspace) copyPaths(paths []string, relative bool) {
	out := slices.Clone(paths)
	if relative {
		for i, p := range out {
			out[i] = w.rel(p)
		}
	}
	mygo.Clipboard.WriteText(strings.Join(out, "\n"))
}

func (w *Workspace) RevealInExplorer(p string) {
	if fsutil.Within(w.Root, p) {
		w.ShowSideView(ExplorerView)
		w.tree.Reveal(p)
		w.tree.Focus()
	}
}

func (w *Workspace) revealInFinder(p string) {
	mygo.Shell.ShowItemInFolder(p)
}

func (w *Workspace) openInTerminal(dir string) {
	applog.Go(func() {
		if out, err := exec.Command("open", "-a", terminalApp, dir).CombinedOutput(); err != nil {
			w.showError("Cannot open Terminal", errorWithOutput(err, out))
		}
	})
}
