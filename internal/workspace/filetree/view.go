package filetree

import (
	"errors"
	"io/fs"
	"path/filepath"
	"slices"
	"strings"

	"github.com/ZerGo0/editor/internal/design/feedback"
	"github.com/ZerGo0/editor/internal/design/field"
	"github.com/ZerGo0/editor/internal/design/list"
	"github.com/ZerGo0/editor/internal/design/token"
	"github.com/ZerGo0/editor/internal/errtext"
	"github.com/ZerGo0/editor/internal/icons"
	"github.com/ZerGo0/editor/internal/workspace/tablabel"
	s "github.com/egoist/mygo/style"
	"github.com/egoist/mygo/ui"
)

const (
	filesLabel       = "Files"
	emptyMessage     = "This folder is empty."
	newFileLabel     = "New File"
	openFolderLabel  = "Open Folder..."
	closeWindowLabel = "Close Window"

	scrollNearest s.Alignment = 0
	noEdgeMargin  float32     = -1
)

var (
	boxShape      = s.Of(s.Grow(1), s.Width(s.Fill), s.MinHeight(0))
	editSlotShape = s.Of(s.Grow(1), s.Height(s.Fill))
	editPlacement = ui.Placement{Side: ui.SideBottom, Align: s.Start, Offset: -token.RowHeight.Px(), EdgeMargin: noEdgeMargin, MatchWidth: true}
)

type Paths []string

type Handlers struct {
	Open       func(p string, preview, focus bool)
	Menu       func(m *ui.Menu, p string)
	Create     func(dir, name string, folder bool) error
	Rename     func(from, name string) error
	Trash      func(paths []string)
	Delete     func(paths []string)
	Paste      func(paths []string, dir string, cut bool)
	Move       func(paths []string, dir string)
	Leave      func()
	Import     func(paths []string, dir string)
	Error      func(title string, err error)
	Validate   func(dir, name string) error
	OpenFolder func()
	Close      func()
	Marker     func(p string) (count int, tone token.Tone)
}

type reveal struct {
	path string
	row  int
}

type emptyState struct {
	filtering bool
	failed    bool
	missing   bool
	message   string
}

func (t *Tree) Focus() {
	t.wantFocus.Set(true)
}

func (t *Tree) View(h Handlers) ui.Element {
	box := ui.Column().Style(boxShape)
	box.Children(func() {
		ui.Show(t.find.open, t.findBar)
		o := list.ViewOptions[node, string]{Label: filesLabel, RowLabel: t.accessName, Empty: t.empty(h),
			Select: t.chosen, SelectMany: t.selection, Expanded: t.open}
		tree := list.Tree(func() []node { return t.decorate(t.shown.Get().roots, h) }, nodeKey,
			func(n node) []node { return t.kidsOf(n, h) }, o,
			func(n node) list.Item { return t.item(n, h) })
		tree.ContextMenu(func(m *ui.Menu) { h.Menu(m, t.Root) })
		tree.OnDrop(func(paths Paths, _ ui.Point) { dropPaths(h, paths, t.Root) })
		if h.Import != nil {
			tree.OnFileDrop(func(files []string) { h.Import(files, t.Root) })
		}
		tree.DragRows(t.dragRows)
		tree.OnKey(func(k ui.KeyEvent) bool { return t.key(k, h) })
		t.mount(tree)
	})
	return box
}

func (t *Tree) kidsOf(n node, h Handlers) []node {
	if !n.dir {
		return nil
	}
	return t.decorate(t.shown.Get().kids[n.path], h)
}

func nodeKey(n node) string {
	return n.path
}

func (t *Tree) mount(tree *ui.TreeElement[node, string]) {
	t.list = tree
	if t.top > 0 {
		tree.ScrollTo(t.top, s.Start)
	}
	ui.Watch(t.wantFocus.Get, func(on, _ bool) {
		if on {
			t.wantFocus.Set(false)
			tree.Focus()
		}
	})
	ui.Watch(func() reveal {
		p := t.pending.Get()
		if p == "" {
			return reveal{}
		}
		i, ok := t.shown.Get().index[p]
		if !ok {
			i = -1
		}
		return reveal{p, i}
	}, func(r, _ reveal) {
		if r.path == "" {
			return
		}
		if r.row >= 0 {
			t.choose(r.path)
			tree.ScrollTo(r.row, scrollNearest)
		}
		t.pending.Set("")
	})
	ui.OnCleanup(func() {
		t.TopRow()
		t.list = nil
	})
}

func (t *Tree) dragRows(rows []int) any {
	order := t.shown.Peek().order
	var out Paths
	for _, i := range rows {
		if i < len(order) && !order[i].placeholder {
			out = append(out, order[i].path)
		}
	}
	if len(out) == 0 {
		return nil
	}
	return out
}

func (t *Tree) decorate(nodes []node, h Handlers) []node {
	if nodes == nil {
		return nil
	}
	e := t.edit.Get()
	query, ignored, clip, git := t.filter(), t.ignored.Get(), t.clip.Get(), t.git.Get()
	for i := range nodes {
		n := &nodes[i]
		n.matches = matchPositions(query, n.name)
		rel, local := t.relOf(n.path)
		n.muted = clip.cut && slices.Contains(clip.paths, n.path) || local && ignored.Has(rel)
		n.git = token.GitNone
		if local {
			n.git = git.statusOf(rel, n.dir)
		}
		n.editing = e != nil && (n.placeholder || !e.create && e.path == n.path)
		n.folder = n.placeholder && e.folder
		n.count, n.tone = 0, token.ToneNeutral
		if !n.editing && h.Marker != nil && !n.dir {
			n.count, n.tone = h.Marker(n.path)
		}
	}
	return nodes
}

func (t *Tree) empty(h Handlers) func() {
	return func() {
		ui.DynamicOn(t.emptyState, func(st emptyState) {
			switch {
			case st.filtering:
				t.noMatches()
			case !st.failed:
				feedback.Empty(feedback.EmptyOptions{Message: emptyMessage, Link: newFileLabel, OnLink: func() { t.StartCreate(t.Root, false, false) }})
			default:
				t.failed(st, h)
			}
		})
	}
}

func (t *Tree) emptyState() emptyState {
	if t.filter() != "" {
		return emptyState{filtering: true}
	}
	err := t.shown.Get().rootErr
	if err == nil {
		return emptyState{}
	}
	return emptyState{failed: true, missing: errors.Is(err, fs.ErrNotExist), message: errtext.Text(err)}
}

func (t *Tree) failed(st emptyState, h Handlers) {
	name := filepath.Base(t.Root)
	o := feedback.EmptyOptions{Icon: icons.Folder, Title: "Cannot read the folder " + name, Message: st.message,
		Action: openFolderLabel, OnAction: h.OpenFolder, Link: closeWindowLabel, OnLink: h.Close}
	if st.missing {
		o.Title = "The folder " + name + " is no longer available"
		o.Message = "It was moved, renamed or deleted, or its drive is not connected."
	}
	feedback.Empty(o)
}

func (t *Tree) key(k ui.KeyEvent, h Handlers) bool {
	if t.edit.Peek() != nil {
		return false
	}
	is := func(mods ui.Modifiers, key ui.Key) bool { return k.Mods == mods && k.Key == key }
	p := t.Selected()
	switch {
	case is(ui.Cmd, ui.KeyV):
		t.paste(t.dirOf(p), h)
	case p == "":
		return false
	case is(ui.Cmd, ui.KeyDown):
		t.activate(p, false, h)
	case is(0, ui.KeySpace):
		t.activate(p, true, h)
	case is(0, ui.KeyEnter) || is(0, ui.KeyF2):
		t.StartRename(p)
	case is(ui.Cmd, ui.KeyBackspace) || is(0, ui.KeyDelete):
		h.Trash(t.SelectedPaths())
	case is(ui.Cmd|ui.Alt, ui.KeyBackspace) || is(ui.Shift, ui.KeyDelete):
		h.Delete(t.SelectedPaths())
	case is(ui.Cmd, ui.KeyC):
		t.SetClipboard(t.SelectedPaths(), false)
	case is(ui.Cmd, ui.KeyX):
		t.SetClipboard(t.SelectedPaths(), true)
	case is(0, ui.KeyEscape) && (t.clip.Peek().cut || t.selection.PeekLen() > 1 || t.find.open.Peek()):
		t.escape()
	default:
		return false
	}
	return true
}

func (t *Tree) escape() {
	switch {
	case t.clip.Peek().cut:
		t.ClearClipboard()
	case t.selection.PeekLen() > 1 && t.Selected() != "":
		t.choose(t.chosen.Peek())
	case t.find.open.Peek():
		t.closeFind()
	}
}

func (t *Tree) dirOf(p string) string {
	switch {
	case p == "":
		return t.Root
	case t.isDir[p]:
		return p
	}
	return filepath.Dir(p)
}

func (t *Tree) paste(dir string, h Handlers) {
	c := t.clip.Peek()
	if len(c.paths) == 0 {
		return
	}
	h.Paste(c.paths, dir, c.cut)
	if c.cut {
		t.ClearClipboard()
	}
}

func dropPaths(h Handlers, paths []string, dir string) {
	if ui.Current().Modifiers()&ui.Alt != 0 && h.Import != nil {
		h.Import(paths, dir)
		return
	}
	h.Move(paths, dir)
}

func (t *Tree) activate(p string, preview bool, h Handlers) {
	if t.isDir[p] {
		t.open.Toggle(p)
		return
	}
	h.Open(p, preview, !preview)
}

func (t *Tree) item(n node, h Handlers) list.Item {
	p := n.path
	label, matches := tablabel.LTRMatches(n.name, n.matches)
	it := list.Item{Label: label, Matches: matches, Leading: t.leading(n), Muted: n.muted, Git: n.git}
	if n.editing {
		it.Content = func() { t.editSlot(h) }
		return it
	}
	it.Count, it.Tone = n.count, n.tone
	if it.Tone != token.ToneNeutral {
		it.Git = token.GitNone
	}
	it.Menu = func(m *ui.Menu) { h.Menu(m, p) }
	it.OnClick = func() { t.activate(p, true, h) }
	it.OnDoubleClick = func() { t.activate(p, false, h) }
	if !n.dir {
		return it
	}
	it.Drop = func(row ui.Element) func() bool {
		over := ui.NewSignal(false)
		row.OnDrop(func(paths Paths, _ ui.Point) { dropPaths(h, paths, p) })
		row.OnDragOver(func(_ Paths, on bool) { over.Set(on) })
		if h.Import != nil {
			row.OnFileDrop(func(files []string) { h.Import(files, p) })
		}
		return over.Get
	}
	return it
}

func (t *Tree) leading(n node) func() {
	name, size := filepath.Base(n.path), token.IconSize.Px()
	if !n.dir {
		return func() { icons.FileIcon(name, n.folder, false, size) }
	}
	return func() {
		ui.DynamicOn(func() bool { return t.open.Has(n.path) }, func(open bool) { icons.FileIcon(name, true, open, size) })
	}
}

func (t *Tree) accessName(n node) string {
	if n.placeholder {
		return editLabel(t.edit.Peek())
	}
	return n.name
}

func editLabel(e *edit) string {
	switch {
	case e == nil:
		return ""
	case e.create && e.folder:
		return "New Folder"
	case e.create:
		return "New File"
	}
	return "Rename"
}

func (t *Tree) editSlot(h Handlers) {
	e := t.edit.Peek()
	if e == nil {
		return
	}
	slot := ui.Box().Style(editSlotShape)
	ui.AttachTo(slot, editPlacement, func(ui.Element) { t.editInput(e, h) })
}

func (t *Tree) editInput(e *edit, h Handlers) {
	label := editLabel(e)
	in := field.TextInput(label, e.value, field.InputOptions{Placeholder: label, AutoFocus: true, Error: e.err.Get})
	in.OnSubmit(func() { t.commit(e, h, true) })
	in.OnShortcut(0, ui.KeyEscape, func() { t.cancel(e, h) })
	ui.Watch(e.value.Get, func(v, _ string) { e.err.Set(validate(e, v, h)) })
	ui.Watch(in.Focused, func(on, was bool) {
		switch {
		case on && !e.selected:
			e.selected = true
			in.SetTextSelection(0, stemLength(e.value.Peek()))
		case !on && was:
			t.commit(e, h, false)
		}
	})
}

func stemLength(name string) int {
	stem := strings.TrimSuffix(name, filepath.Ext(name))
	if stem == "" {
		stem = name
	}
	return len([]rune(stem))
}

func validate(e *edit, value string, h Handlers) string {
	name := strings.TrimSpace(value)
	if h.Validate == nil || name == "" || !e.create && name == filepath.Base(e.path) {
		return ""
	}
	dir := e.path
	if !e.create {
		dir = filepath.Dir(e.path)
	}
	if err := h.Validate(dir, name); err != nil {
		return errtext.Text(err)
	}
	return ""
}

func (t *Tree) cancel(e *edit, h Handlers) {
	if t.edit.Peek() != e {
		return
	}
	t.endEdit(!e.returnFocus)
	if e.returnFocus {
		h.Leave()
	}
}

func (t *Tree) commit(e *edit, h Handlers, keep bool) {
	if t.edit.Peek() != e {
		return
	}
	name := strings.TrimSpace(e.value.Peek())
	if name == "" || !e.create && name == filepath.Base(e.path) {
		t.endEdit(keep)
		return
	}
	var err error
	if e.create {
		err = h.Create(e.path, name, e.folder)
	} else {
		err = h.Rename(e.path, name)
	}
	if err == nil {
		t.endEdit(keep)
		return
	}
	if keep {
		e.err.Set(errtext.Text(err))
		return
	}
	t.endEdit(false)
	if h.Error != nil {
		h.Error(failTitle(e, name), err)
	}
}

func failTitle(e *edit, name string) string {
	if e.create {
		return "Cannot create " + name
	}
	return "Cannot rename " + filepath.Base(e.path)
}
