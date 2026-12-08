package multidiff

import (
	"sort"

	"github.com/ZerGo0/editor/internal/design/token"
	"github.com/ZerGo0/editor/internal/git/diffmode"
	"github.com/egoist/mygo/ui"
)

const (
	MaxHeld        = 16
	buildsPerFrame = 2
	minPlaceholder = 2
)

type rowKind uint8

const (
	rowHeader rowKind = iota
	rowBody
	rowSection
)

type row struct {
	entry int
	kind  rowKind
}

type Stats struct {
	Loads int
	Built int
}

type View struct {
	entries    []Entry
	files      map[string]*File
	open       map[string]bool
	rows       []row
	headerRow  map[string]int
	laid       uint64
	rev        *ui.Signal[uint64]
	gen        uint64
	reveal     string
	revealPath string
	requests   *ui.Signal[uint64]
	mounts     *ui.Signal[uint64]
	queued     bool
	top        *ui.Signal[int]
	layout     *ui.Signal[int]
	tree       treeState
	nav        *ui.Signal[navTarget]
	opts       Options
	builds     int
	tick       *ui.Signal[uint64]
	uses       uint64
	focus      focusState
	scroll     *ui.ScrollState
	list       *ui.ListElement[item, string]
	root       ui.Element
	post       func(func())
	width      func() float32
	Stats      Stats
}

func New() *View {
	return &View{
		files: map[string]*File{}, open: map[string]bool{}, rev: ui.NewSignal[uint64](1), requests: ui.NewSignal[uint64](0),
		mounts: ui.NewSignal[uint64](0), top: ui.NewSignal(0), layout: ui.NewSignal(0), tree: newTree(), nav: ui.NewSignal(navTarget{}),
		tick: ui.NewSignal[uint64](0), focus: focusState{wanted: ui.NewSignal(false)}, scroll: ui.NewScrollState(),
	}
}

func bump(sig *ui.Signal[uint64]) { sig.Set(sig.Peek() + 1) }

func (v *View) Entries() []Entry { return v.entries }

func (v *View) Layout() int { return v.layout.Get() }

func (v *View) SetLayout(layout int) { v.layout.Set(layout) }

func (v *View) Tree() (width float32, shown bool) { return v.tree.width.Get(), v.tree.shown.Get() }

func (v *View) SetTree(width float32, shown bool) {
	if width > 0 {
		v.tree.width.Set(width)
	}
	v.tree.shown.Set(shown)
	v.tree.forced.Set(false)
}

func (v *View) SetEntries(entries []Entry) {
	old := v.files
	v.files = make(map[string]*File, len(entries))
	sortTreeOrder(entries)
	v.entries = entries
	for i := range entries {
		e := &entries[i]
		if !e.isFile() {
			continue
		}
		f := old[e.Key]
		delete(old, e.Key)
		if f == nil {
			f = newFile()
		}
		prev := f.entry
		f.entry = e
		if prev != nil && prev.Fingerprint != "" && prev.Fingerprint != e.Fingerprint {
			delete(v.open, e.Key)
			if f.state != nil && f.engine != nil && e.Patch == nil {
				f.reload()
			} else {
				f.drop()
				f = newFile()
				f.entry = e
			}
		}
		v.files[e.Key] = f
		f.changed()
	}
	for _, f := range old {
		f.drop()
	}
	v.gen++
	bump(v.rev)
}

func (v *View) Close() {
	for _, f := range v.files {
		f.drop()
	}
}

func (v *View) Reveal(key string) {
	v.reveal = key
	bump(v.requests)
}

func (v *View) RevealPath(path string) {
	v.revealPath = path
	bump(v.requests)
}

func (v *View) keyOfPath(path string) (string, bool) {
	for i := range v.entries {
		if e := &v.entries[i]; e.isFile() && e.Path == path {
			return e.Key, true
		}
	}
	return "", false
}

func (v *View) Held() int {
	n := 0
	for _, f := range v.files {
		if f.held() {
			n++
		}
	}
	return n
}

func (v *View) Top() string {
	top := v.top.Get()
	if top < 0 || top >= len(v.entries) {
		return ""
	}
	return v.entries[top].Key
}

func (v *View) File(key string) *File { return v.files[key] }

func (v *View) CurrentPath() (string, bool) {
	top := v.top.Get()
	if top < 0 || top >= len(v.entries) || !v.entries[top].isFile() {
		return "", false
	}
	return v.entries[top].Path, true
}

func (v *View) isOpen(e *Entry) bool {
	if open, ok := v.open[e.Key]; ok {
		return open
	}
	if e.noted() {
		return false
	}
	return !v.viewed(e)
}

func (v *View) viewed(e *Entry) bool {
	return v.opts.Viewed != nil && v.opts.Viewed.IsViewed(v.opts.Set, e)
}

func (v *View) setOpen(e *Entry, open bool) {
	v.open[e.Key] = open
	bump(v.rev)
}

func (v *View) setAll(open bool) {
	for i := range v.entries {
		if v.entries[i].isFile() {
			v.open[v.entries[i].Key] = open
		}
	}
	bump(v.rev)
}

func (v *View) currentRows() []row {
	if rev := v.rev.Get(); rev != v.laid {
		v.layoutRows()
		v.laid = rev
	}
	return v.rows
}

func (v *View) layoutRows() {
	v.rows = v.rows[:0]
	v.headerRow = make(map[string]int, len(v.entries))
	for i := range v.entries {
		e := &v.entries[i]
		if !e.isFile() {
			v.rows = append(v.rows, row{i, rowSection})
			continue
		}
		v.headerRow[e.Key] = len(v.rows)
		v.rows = append(v.rows, row{i, rowHeader})
		if v.isOpen(e) {
			v.rows = append(v.rows, row{i, rowBody})
		}
	}
}

func (v *View) nextUse() uint64 {
	v.uses++
	return v.uses
}

func (v *View) evict() {
	var held []*File
	for _, f := range v.files {
		if f.held() {
			held = append(held, f)
		}
	}
	if len(held) <= MaxHeld {
		return
	}
	sort.Slice(held, func(i, j int) bool { return held[i].used < held[j].used })
	extra := len(held) - MaxHeld
	for _, f := range held {
		if extra == 0 {
			return
		}
		if f.mounted == 0 {
			f.drop()
			extra--
		}
	}
}

func (v *View) current() *File {
	top := v.top.Get()
	if top < 0 || top >= len(v.entries) {
		return nil
	}
	return v.files[v.entries[top].Key]
}

func (v *View) engine() *diffmode.Engine {
	if f := v.current(); f != nil {
		f.rev.Get()
		return f.engine
	}
	return nil
}

func (v *View) fileIndexes() []int {
	var out []int
	for i := range v.entries {
		if v.entries[i].isFile() {
			out = append(out, i)
		}
	}
	return out
}

func (v *View) updateTop(first int) {
	rows := v.currentRows()
	if first < 0 || first >= len(rows) {
		return
	}
	i := first
	for i < len(rows) && rows[i].kind == rowSection {
		i++
	}
	if i < len(rows) {
		v.top.Set(rows[i].entry)
	}
}

func (v *View) placeholderHeight(f *File) float32 {
	if f.height > 0 {
		return f.height
	}
	return float32(max(f.entry.weight(), minPlaceholder)) * v.lineHeight()
}

func (v *View) lineHeight() float32 {
	var height float32
	rows := 0
	for _, f := range v.files {
		if w := f.entry.weight(); f.height > 0 && w > 0 {
			height += f.height
			rows += w
		}
	}
	if rows == 0 {
		return token.RowHeight.Px()
	}
	return height / float32(rows)
}

func (v *View) treeShown() bool {
	if !v.tree.shown.Get() {
		return false
	}
	if v.tree.forced.Get() || v.width == nil {
		return true
	}
	w := v.width()
	return w == 0 || w >= treeMinTabWidth()
}

func treeMinTabWidth() float32 { return token.DialogWidth.Px() + token.SidebarMinWidth.Px() }
