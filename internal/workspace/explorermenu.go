package workspace

import (
	"github.com/ZerGo0/editor/internal/design/action"
	"github.com/egoist/mygo/ui"
)

const (
	compareSelectedID   = "compareSelected"
	revealInFinderID    = "workbench.action.files.revealActiveFileInFinder"
	copyPathID          = "workbench.action.files.copyPathOfActiveFile"
	copyRelativePathID  = "workbench.action.files.copyRelativePathOfActiveFile"
	openInTerminalLabel = "Open in External Terminal"
)

func (w *Workspace) treeMenu(m *ui.Menu, p string) {
	dir := w.dirOf(p)
	root := p == w.Root
	file := !root && !w.tree.IsDir(p)
	targets := w.tree.Targets(p)
	if !file {
		m.Item(newFileLabel + "...").OnClick(func() {
			w.startCreate(dir, false)
		})
		m.Item(newFolderLabel + "...").OnClick(func() {
			w.startCreate(dir, true)
		})
	}
	if file {
		commandItem(m, openToSideID).OnClick(func() {
			w.openToSide(p)
		})
	}
	action.Item(m, revealInFinderLabel, w.commandOptions(revealInFinderID)).OnClick(func() {
		w.revealInFinder(p)
	})
	m.Item(openInTerminalLabel).OnClick(func() {
		w.openInTerminal(dir)
	})
	m.Separator()
	if file {
		w.compareItems(m, p, targets)
		m.Separator()
		m.Item(showHistoryLabel).OnClick(func() {
			w.showFileHistory(p)
		})
	} else {
		commandItem(m, findInFolderID).OnClick(func() {
			w.findInFolder(dir)
		})
	}
	m.Separator()
	w.clipboardItems(m, targets, dir, root, file)
	m.Separator()
	w.pathItems(m, targets...)
	if root {
		return
	}
	m.Separator()
	m.Item(renameLabel+"...").Shortcut(0, ui.KeyEnter).Disabled(len(targets) > 1).OnClick(func() {
		w.tree.StartRename(p)
	})
	m.Item(deleteLabel).Shortcut(ui.Cmd, ui.KeyBackspace).OnClick(func() {
		w.trash(targets)
	})
}

func (w *Workspace) compareItems(m *ui.Menu, p string, targets []string) {
	if left, right, ok := w.filePair(targets); ok {
		commandItem(m, compareSelectedID).OnClick(func() {
			w.compareWith(left, right)
		})
		return
	}
	commandItem(m, selectForCompareID).OnClick(func() {
		w.compareSource = p
	})
	if w.canCompareWith(p) {
		commandItem(m, compareFilesID).OnClick(func() {
			w.compareWith(w.compareSource, p)
		})
	}
}

func (w *Workspace) clipboardItems(m *ui.Menu, targets []string, dir string, root, file bool) {
	if !root {
		m.Item("Cut").Shortcut(ui.Cmd, ui.KeyX).OnClick(func() {
			w.tree.SetClipboard(targets, true)
		})
		m.Item("Copy").Shortcut(ui.Cmd, ui.KeyC).OnClick(func() {
			w.tree.SetClipboard(targets, false)
		})
	}
	if file {
		return
	}
	clip, cut := w.tree.Clipboard()
	m.Item(pasteLabel).Shortcut(ui.Cmd, ui.KeyV).Disabled(len(clip) == 0).OnClick(func() {
		w.pasteEntries(clip, dir, cut)
		if cut {
			w.tree.ClearClipboard()
		}
	})
}

func commandItem(m *ui.Menu, id string) *ui.MenuItem {
	info, _ := action.Lookup(id)
	return action.Item(m, info.Title, action.ItemOptions{Detail: info.Keys, Disabled: info.Disabled, ID: id})
}
