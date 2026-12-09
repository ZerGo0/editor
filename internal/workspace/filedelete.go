package workspace

import (
	"fmt"
	"os"
	"path/filepath"
	"strings"

	"github.com/ZerGo0/editor/internal/applog"
	"github.com/ZerGo0/editor/internal/desktop"
	"github.com/ZerGo0/editor/internal/fsutil"
	"github.com/ZerGo0/editor/internal/settings"
	"github.com/ZerGo0/editor/internal/workspace/filetree"
	"github.com/egoist/mygo"
)

const (
	deleteLabel            = "Delete"
	deletePermanentlyLabel = "Delete Permanently"
	doNotAskAgainLabel     = "Do not ask me again"
	irreversibleDetail     = "This action is irreversible!"
	dirtyDeleteDetail      = "Your changes will be lost if you don't save them."
	trashFailedMessage     = "Failed to delete using the Trash. Do you want to permanently delete instead?"
	maxConfirmFiles        = 10
)

type deleteRequest struct {
	paths    []string
	folders  int
	dirty    int
	useTrash bool
	confirm  bool
}

func (w *Workspace) trash(paths []string) {
	w.deleteEntries(paths, true)
}

func (w *Workspace) deletePermanently(paths []string) {
	w.deleteEntries(paths, false)
}

func (w *Workspace) deleteEntries(paths []string, useTrash bool) {
	if len(paths) == 0 {
		return
	}
	r := deleteRequest{paths: paths, useTrash: useTrash, confirm: w.settings.Bool(settings.ConfirmDelete)}
	for _, p := range paths {
		if w.tree.IsDir(p) {
			r.folders++
		}
	}
	for path, e := range w.docs {
		if e.doc != nil && e.doc.Modified() && within(paths, path) {
			r.dirty++
		}
	}
	applog.Go(func() {
		ok, dontAsk := w.confirmDeleteRequest(r)
		if !ok {
			return
		}
		if dontAsk {
			w.update(func() { w.UpdateSetting(settings.ConfirmDelete, false) })
		}
		var ch *filetree.Change
		rest := paths
		if useTrash {
			ch, rest = trashAll(paths)
			if len(rest) > 0 {
				if ok, _ := w.askDelete(mygo.MessageWarning, trashFailedMessage, irreversibleDetail, deletePermanentlyLabel, ""); !ok {
					rest = nil
				}
			}
		}
		gone, err := removeAll(rest)
		w.update(func() {
			if err != nil {
				w.showError("Cannot delete "+filepath.Base(rest[len(gone)]), err)
			}
			if ch != nil && len(ch.Removed) > 0 {
				for _, e := range ch.Removed {
					w.removed(e.Path)
				}
				w.tree.Record(ch)
			}
			for _, p := range gone {
				w.removed(p)
			}
		})
	})
}

func within(paths []string, p string) bool {
	for _, root := range paths {
		if p == root || fsutil.Within(root, p) {
			return true
		}
	}
	return false
}

func (w *Workspace) confirmDeleteRequest(r deleteRequest) (ok, dontAsk bool) {
	button := deleteLabel
	if r.useTrash {
		button = trashLabel
	}
	if r.dirty > 0 {
		return w.askDelete(mygo.MessageWarning, dirtyDeleteMessage(r), dirtyDeleteDetail, button, "")
	}
	if !r.confirm {
		return true, false
	}
	message, detail := deleteMessage(r)
	if detail != "" {
		detail += "\n"
	}
	if !r.useTrash {
		return w.askDelete(mygo.MessageWarning, message, detail+irreversibleDetail, button, "")
	}
	restore := "You can restore this file from the Trash."
	if len(r.paths) > 1 {
		restore = "You can restore these files from the Trash."
	}
	return w.askDelete(mygo.MessageQuestion, message, detail+restore, button, doNotAskAgainLabel)
}

func (w *Workspace) askDelete(kind mygo.MessageType, message, detail, button, checkbox string) (ok, checked bool) {
	res, err := desktop.Message(mygo.MessageOptions{
		Parent:             w.win,
		Type:               kind,
		Message:            message,
		Detail:             detail,
		Buttons:            []string{button, "Cancel"},
		CancelButton:       1,
		DestructiveButtons: []int{0},
		CheckboxLabel:      checkbox,
	})
	if err != nil || res.Button != 0 {
		return false, false
	}
	return true, res.CheckboxChecked
}

func dirtyDeleteMessage(r deleteRequest) string {
	name := filepath.Base(r.paths[0])
	switch {
	case len(r.paths) > 1:
		return "You are deleting files with unsaved changes. Do you want to continue?"
	case r.folders == 0:
		return fmt.Sprintf("You are deleting %s with unsaved changes. Do you want to continue?", name)
	case r.dirty == 1:
		return fmt.Sprintf("You are deleting a folder %s with unsaved changes in 1 file. Do you want to continue?", name)
	}
	return fmt.Sprintf("You are deleting a folder %s with unsaved changes in %d files. Do you want to continue?", name, r.dirty)
}

func deleteMessage(r deleteRequest) (message, detail string) {
	verb := "delete"
	if !r.useTrash {
		verb = "permanently delete"
	}
	n := len(r.paths)
	if n == 1 {
		name := filepath.Base(r.paths[0])
		if r.folders == 1 {
			return fmt.Sprintf("Are you sure you want to %s '%s' and its contents?", verb, name), ""
		}
		return fmt.Sprintf("Are you sure you want to %s '%s'?", verb, name), ""
	}
	switch r.folders {
	case 0:
		message = fmt.Sprintf("Are you sure you want to %s the following %d files?", verb, n)
	case n:
		message = fmt.Sprintf("Are you sure you want to %s the following %d directories and their contents?", verb, n)
	default:
		message = fmt.Sprintf("Are you sure you want to %s the following %d files/directories and their contents?", verb, n)
	}
	return message, fileNamesMessage(r.paths)
}

func fileNamesMessage(paths []string) string {
	lines := make([]string, 0, maxConfirmFiles+2)
	for _, p := range paths[:min(len(paths), maxConfirmFiles)] {
		lines = append(lines, filepath.Base(p))
	}
	switch hidden := len(paths) - maxConfirmFiles; {
	case hidden == 1:
		lines = append(lines, "...1 additional file not shown")
	case hidden > 1:
		lines = append(lines, fmt.Sprintf("...%d additional files not shown", hidden))
	}
	return strings.Join(append(lines, ""), "\n")
}

func trashAll(paths []string) (*filetree.Change, []string) {
	ch := &filetree.Change{Label: trashLabel}
	for i, p := range paths {
		trashed, err := desktop.TrashItemResult(p)
		if err != nil {
			return ch, paths[i:]
		}
		ch.Removed = append(ch.Removed, filetree.Trashed{Path: p, Trash: trashed})
	}
	return ch, nil
}

func removeAll(paths []string) ([]string, error) {
	var gone []string
	for _, p := range paths {
		if err := os.RemoveAll(p); err != nil {
			return gone, err
		}
		gone = append(gone, p)
	}
	return gone, nil
}
