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
		if m.Item(newFileLabel + "...").Chosen() {
			w.startCreate(dir, false)
		}
		if m.Item(newFolderLabel + "...").Chosen() {
			w.startCreate(dir, true)
		}
	}
	if file && commandItem(m, openToSideID).Chosen() {
		w.openToSide(p)
	}
	if action.Item(m, revealInFinderLabel, w.commandOptions(revealInFinderID)).Chosen() {
		w.revealInFinder(p)
	}
	if m.Item(openInTerminalLabel).Chosen() {
		w.openInTerminal(dir)
	}
	m.Separator()
	if file {
		w.compareItems(m, p, targets)
		m.Separator()
		if m.Item(showHistoryLabel).Chosen() {
			w.showFileHistory(p)
		}
	} else if commandItem(m, findInFolderID).Chosen() {
		w.findInFolder(dir)
	}
	m.Separator()
	w.clipboardItems(m, targets, dir, root, file)
	m.Separator()
	w.pathItems(m, targets...)
	if root {
		return
	}
	m.Separator()
	if m.Item(renameLabel+"...").Shortcut(0, ui.KeyEnter).Disabled(len(targets) > 1).Chosen() {
		w.tree.StartRename(p)
	}
	if m.Item(deleteLabel).Shortcut(ui.Cmd, ui.KeyBackspace).Chosen() {
		w.trash(targets)
	}
}

func (w *Workspace) compareItems(m *ui.Menu, p string, targets []string) {
	if left, right, ok := w.filePair(targets); ok {
		if commandItem(m, compareSelectedID).Chosen() {
			w.compareWith(left, right)
		}
		return
	}
	if commandItem(m, selectForCompareID).Chosen() {
		w.compareSource = p
	}
	if w.canCompareWith(p) && commandItem(m, compareFilesID).Chosen() {
		w.compareWith(w.compareSource, p)
	}
}

func (w *Workspace) clipboardItems(m *ui.Menu, targets []string, dir string, root, file bool) {
	if !root {
		if m.Item("Cut").Shortcut(ui.Cmd, ui.KeyX).Chosen() {
			w.tree.SetClipboard(targets, true)
		}
		if m.Item("Copy").Shortcut(ui.Cmd, ui.KeyC).Chosen() {
			w.tree.SetClipboard(targets, false)
		}
	}
	if file {
		return
	}
	clip, cut := w.tree.Clipboard()
	if m.Item(pasteLabel).Shortcut(ui.Cmd, ui.KeyV).Disabled(len(clip) == 0).Chosen() {
		w.pasteEntries(clip, dir, cut)
		if cut {
			w.tree.ClearClipboard()
		}
	}
}

func commandItem(m *ui.Menu, id string) *ui.MenuItem {
	info, _ := action.Lookup(id)
	return action.Item(m, info.Title, action.ItemOptions{Detail: info.Keys, Disabled: info.Disabled, ID: id})
}
