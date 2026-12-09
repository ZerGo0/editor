package workspace

import (
	"context"
	"errors"
	"io/fs"
	"os"
	"path/filepath"
	"slices"
	"strings"
	"time"

	"github.com/ZerGo0/editor/internal/applog"
	"github.com/ZerGo0/editor/internal/backup"
	"github.com/ZerGo0/editor/internal/document"
	"github.com/ZerGo0/editor/internal/fsutil"
	"github.com/ZerGo0/editor/internal/largefile"
	"github.com/ZerGo0/editor/internal/layout"
	"github.com/ZerGo0/editor/internal/viewer"
	"github.com/ZerGo0/editor/internal/workspace/notices"
	"github.com/egoist/mygo/ui/editor"
)

const (
	revealInFinderLabel = "Reveal in Finder"
	saveAsLabel         = "Save As..."
	retryLabel          = "Retry"
)

type docEntry struct {
	doc       *document.Document
	err       error
	loading   bool
	autoSaved uint64
	large     *largefile.State
	saving    bool
	kind      viewer.Kind
	stamp     fileStamp
	since     time.Time
	deleted   bool
	ready     []func()
}

func (w *Workspace) entry(path string) *docEntry {
	if e, ok := w.docs[path]; ok {
		return e
	}
	e := &docEntry{loading: true, since: time.Now()}
	w.docs[path] = e
	asText := w.viewers.asText[path]
	meta, restore := w.takeBackup(path)
	store := w.hot.store
	w.refreshEditorConfig([]string{path})
	load := func() loaded {
		var l loaded
		if isUntitled(path) {
			l.doc = document.Empty(path)
		} else {
			l.doc, l.kind, l.stamp, l.err = loadFile(path, asText)
		}
		if restore {
			l.backup, _, l.backupErr = store.Read(path)
		}
		return l
	}
	if w.win == nil {
		w.finishLoad(e, path, load(), meta, restore)
		return e
	}
	applog.Go(func() {
		l := load()
		w.update(func() { w.finishLoad(e, path, l, meta, restore) })
	})
	return e
}

type loaded struct {
	doc       *document.Document
	kind      viewer.Kind
	stamp     fileStamp
	err       error
	backup    string
	backupErr error
}

func (w *Workspace) finishLoad(e *docEntry, path string, l loaded, meta backup.Meta, restore bool) {
	e.doc, e.kind, e.stamp, e.err, e.loading = l.doc, l.kind, l.stamp, l.err, false
	if restore {
		w.restoreBackup(e, path, l.backup, meta, l.backupErr)
	}
	ready := e.ready
	e.ready = nil
	for _, fn := range ready {
		fn()
	}
	w.layoutChanged()
}

func (w *Workspace) ensureEditor(t *layout.Tab) *docEntry {
	e := w.entry(t.Path)
	if t.Editor != nil || e.doc == nil || !e.doc.Editable() {
		return e
	}
	t.Editor = &editor.State{Buffer: e.doc.Buffer, ReadOnly: e.doc.ReadOnly}
	t.Editor.OnGutterClick = func(line int) { w.gutterClick(t, line) }
	w.attachCompletions(t.Editor)
	w.configure(t.Editor, t.Path)
	defer w.applyDiagnostics(t.Path)
	if t.Restore == nil {
		t.Restore = w.takeViewState(t.Path)
	}
	if t.Restore != nil {
		applyPosition(t.Editor, e.doc.Buffer, t.Restore)
	}
	t.Restore = nil
	return e
}

func (w *Workspace) doc(path string) *document.Document {
	if e, ok := w.docs[path]; ok {
		return e.doc
	}
	return nil
}

func (w *Workspace) docOf(t *layout.Tab) *document.Document {
	if t == nil {
		return nil
	}
	return w.doc(t.Path)
}

func (w *Workspace) tabs() []*layout.Tab {
	var out []*layout.Tab
	for _, g := range w.layout.Groups() {
		out = append(out, g.Tabs...)
	}
	return out
}

func (w *Workspace) dropUnused() {
	open := map[string]bool{}
	for _, t := range w.tabs() {
		open[t.Path] = true
	}
	for path, e := range w.docs {
		if !open[path] {
			if e.doc != nil {
				e.doc.Close()
			}
			delete(w.docs, path)
			w.deleteBackup(path)
		}
	}
	w.dropPendingBackups(open)
	w.dropUnusedBrackets(open)
	w.dropUnusedEditorConfig(open)
	w.dropUnusedWrapping(open)
	w.dropUnusedViews(open)
	w.dropUnusedViewers(open)
	w.finishCommitMessages(open)
	for path := range w.symbols {
		if !open[path] {
			delete(w.symbols, path)
		}
	}
}

func (w *Workspace) modified() []*document.Document {
	var out []*document.Document
	for _, e := range w.docs {
		if e.doc != nil && e.doc.Modified() {
			out = append(out, e.doc)
		}
	}
	slices.SortFunc(out, func(a, b *document.Document) int { return strings.Compare(a.Path, b.Path) })
	return out
}

func (w *Workspace) HasUnsaved() bool {
	return len(w.modified()) > 0
}

func (w *Workspace) save(docs []*document.Document) bool {
	for _, d := range docs {
		if isUntitled(d.Path) {
			continue
		}
		if d.Large != nil {
			w.saveLarge(d)
			continue
		}
		w.prepareSave(d)
		err := d.Save()
		w.syncReadOnly(d)
		if err != nil {
			w.saveFailed(d, err)
			return false
		}
		if e := w.docs[d.Path]; e != nil {
			e.deleted = false
		}
		w.recordHistory(d.Path, "")
	}
	return true
}

func (w *Workspace) editedDoc(t *layout.Tab) *document.Document {
	if v := w.virtual[t.Path]; v != nil && v.edits != "" {
		return w.doc(v.edits)
	}
	return w.doc(t.Path)
}

func (w *Workspace) Save() {
	if t := w.active.ActiveTab(); t != nil {
		if d := w.editedDoc(t); d != nil && (d.Editable() || d.Large != nil) {
			t.Preview = false
			w.saveThen([]*document.Document{d}, nil)
		}
	}
}

func (w *Workspace) SaveAll() {
	w.saveThen(w.modified(), nil)
}

func (w *Workspace) saveFailed(d *document.Document, err error) {
	var notUTF8 *document.NotUTF8Error
	title := "Cannot save " + filepath.Base(d.Path)
	reveal := notices.Action{Label: revealInFinderLabel, Run: func() { w.revealInFinder(d.Path) }}
	saveAs := notices.Action{Label: saveAsLabel, Run: func() { w.saveAs(d) }}
	switch {
	case errors.As(err, &notUTF8):
		w.showError(title, err, reveal)
	case errors.Is(err, fs.ErrPermission):
		w.showError(title, err, saveAs, reveal)
	default:
		w.showError(title, err, saveAs, notices.Action{Label: retryLabel, Run: func() { w.saveThen([]*document.Document{d}, nil) }})
	}
}

func (w *Workspace) syncReadOnly(d *document.Document) {
	for _, t := range w.tabs() {
		if t.Path == d.Path && t.Editor != nil {
			t.Editor.ReadOnly = d.ReadOnly
			t.Editor.Refresh()
		}
	}
}

func (w *Workspace) deleted(path string) bool {
	e := w.docs[path]
	return e != nil && e.deleted
}

func (w *Workspace) checkFiles(dir string) {
	for path, e := range w.docs {
		d := e.doc
		if d == nil || !onDisk(path) || !fsutil.Within(dir, path) {
			continue
		}
		wasDeleted, wasLocked := e.deleted, d.Locked
		applog.Go(func() {
			_, err := os.Stat(path)
			gone := errors.Is(err, fs.ErrNotExist)
			locked := err == nil && d.Large == nil && !fsutil.Writable(path)
			if gone == wasDeleted && (gone || locked == wasLocked) {
				return
			}
			w.update(func() {
				e.deleted = gone
				if !gone {
					d.SetLocked(locked)
					w.syncReadOnly(d)
				}
			})
		})
	}
}

func (w *Workspace) reloadChanged(dir string) {
	w.checkFiles(dir)
	for path, e := range w.docs {
		d := e.doc
		if d == nil || !d.Editable() || d.Modified() || !fsutil.Within(dir, path) || !d.ChangedOnDisk() {
			continue
		}
		applog.Go(func() {
			s, err := d.ReadDisk()
			if err != nil {
				return
			}
			w.update(func() {
				if d.ApplyDisk(s) {
					w.recordHistory(d.Path, externalChangeLabel)
				}
			})
		})
	}
}

func (w *Workspace) saveLarge(d *document.Document) {
	e := w.docs[d.Path]
	if e == nil || e.saving {
		return
	}
	e.saving = true
	name := filepath.Base(d.Path)
	ctx, cancel := context.WithCancel(w.ctx)
	id := w.busyNotice("Saving "+name+"...", cancel)
	applog.Go(func() {
		err := d.SaveLarge(ctx, nil)
		cancel()
		w.update(func() {
			e.saving = false
			w.closeNotice(id)
			switch {
			case errors.Is(err, context.Canceled):
				w.setNotice("Canceled saving " + name)
			case err != nil:
				w.saveFailed(d, err)
			default:
				w.setNotice("Saved " + name)
			}
		})
	})
}
