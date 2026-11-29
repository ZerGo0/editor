package multidiff

import (
	"sort"

	"github.com/ZerGo0/editor/internal/design/token"
	"github.com/ZerGo0/editor/internal/git/diffmode"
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
	dirty      bool
	stack      stack
	frame      uint64
	reveal     string
	revealPath string
	top        int
	layout     int
	tree       treeState
	nav        navTarget
	opts       Options
	builds     int
	width      float32
	focus      focusState
	Stats      Stats
}

func New() *View {
	return &View{files: map[string]*File{}, open: map[string]bool{}, dirty: true, tree: newTree()}
}

func (v *View) Entries() []Entry { return v.entries }

func (v *View) Layout() int { return v.layout }

func (v *View) SetLayout(layout int) { v.layout = layout }

func (v *View) Tree() (width float32, shown bool) { return v.tree.width, v.tree.shown }

func (v *View) SetTree(width float32, shown bool) {
	if width > 0 {
		v.tree.width = width
	}
	v.tree.shown, v.tree.forced = shown, false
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
		if f != nil && f.entry.Fingerprint != "" && f.entry.Fingerprint != e.Fingerprint {
			delete(v.open, e.Key)
			if f.state != nil && f.engine != nil && e.Patch == nil {
				f.reload()
			} else {
				f.drop()
				f = nil
			}
		}
		if f == nil {
			f = &File{}
		}
		f.entry = e
		v.files[e.Key] = f
	}
	for _, f := range old {
		f.drop()
	}
	v.dirty, v.tree.dirty = true, true
}

func (v *View) Close() {
	for _, f := range v.files {
		f.drop()
	}
}

func (v *View) Reveal(key string) { v.reveal = key }

func (v *View) RevealPath(path string) { v.revealPath = path }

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
	if v.top < 0 || v.top >= len(v.entries) {
		return ""
	}
	return v.entries[v.top].Key
}

func (v *View) File(key string) *File { return v.files[key] }

func (v *View) CurrentPath() (string, bool) {
	if v.top < 0 || v.top >= len(v.entries) || !v.entries[v.top].isFile() {
		return "", false
	}
	return v.entries[v.top].Path, true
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
	v.dirty = true
}

func (v *View) setAll(open bool) {
	for i := range v.entries {
		if v.entries[i].isFile() {
			v.open[v.entries[i].Key] = open
		}
	}
	v.dirty = true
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
	v.dirty = false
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
	for _, f := range held[:len(held)-MaxHeld] {
		if f.used != v.frame {
			f.drop()
		}
	}
}

func (v *View) current() *File {
	if v.top < 0 || v.top >= len(v.entries) {
		return nil
	}
	return v.files[v.entries[v.top].Key]
}

func (v *View) engine() *diffmode.Engine {
	if f := v.current(); f != nil {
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

func (v *View) updateTop() {
	first := v.stack.first
	if first < 0 || first >= len(v.rows) {
		return
	}
	i := first
	for i < len(v.rows) && v.rows[i].kind == rowSection {
		i++
	}
	if i < len(v.rows) {
		v.top = v.rows[i].entry
	}
}

func (v *View) placeholderHeight(f *File) float32 {
	if f.height > 0 {
		return f.height
	}
	return float32(max(f.entry.weight(), minPlaceholder)) * v.stack.linePx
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
	return v.tree.shown && (v.tree.forced || v.width == 0 || v.width >= treeMinTabWidth())
}

func treeMinTabWidth() float32 { return token.DialogWidth.Px() + token.SidebarMinWidth.Px() }
