package filetree

import (
	"cmp"
	"os"
	"path/filepath"
	"slices"
	"strings"

	"github.com/ZerGo0/editor/internal/design/token"
	"github.com/ZerGo0/editor/internal/fsutil"
	s "github.com/egoist/mygo/style"
	"github.com/egoist/mygo/ui"
)

const newEntryName = "\x00new"

type Tree struct {
	Root      string
	Hidden    func(path string) bool
	dirs      map[string][]string
	isDir     map[string]bool
	chainTop  map[string]string
	rootErr   error
	gen       *ui.Signal[int]
	shown     *ui.Memo[snapshot]
	open      *ui.Set[string]
	chosen    *ui.Signal[string]
	selection *ui.Set[string]
	pending   *ui.Signal[string]
	wantFocus *ui.Signal[bool]
	ignored   *ui.Signal[Ignored]
	clip      *ui.Signal[clipboard]
	edit      *ui.Signal[*edit]
	git       *ui.Signal[gitState]
	find      finder
	list      *ui.TreeElement[node, string]
	top       int
	shownHint int
	history   history
}

type node struct {
	path        string
	name        string
	matches     []int
	dir         bool
	placeholder bool
	folder      bool
	editing     bool
	muted       bool
	git         token.GitStatus
	count       int
	tone        token.Tone
}

type snapshot struct {
	roots   []node
	kids    map[string][]node
	order   []*node
	index   map[string]int
	rootErr error
}

type clipboard struct {
	paths []string
	cut   bool
}

type edit struct {
	path        string
	create      bool
	folder      bool
	returnFocus bool
	selected    bool
	value       *ui.Signal[string]
	err         *ui.Signal[string]
}

func New(root string, expanded []string) *Tree {
	t := &Tree{
		Root:      root,
		dirs:      map[string][]string{},
		isDir:     map[string]bool{root: true},
		chainTop:  map[string]string{},
		gen:       ui.NewSignal(0),
		open:      ui.NewSet(expanded...),
		chosen:    ui.NewSignal(""),
		selection: ui.NewSet[string](),
		pending:   ui.NewSignal(""),
		wantFocus: ui.NewSignal(false),
		ignored:   ui.NewSignalFunc(Ignored{}, nil),
		clip:      ui.NewSignalFunc(clipboard{}, nil),
		edit:      ui.NewSignal[*edit](nil),
		git:       ui.NewSignalFunc(gitState{}, nil),
		find:      newFinder(),
	}
	for _, p := range expanded {
		t.isDir[p] = true
	}
	t.shown = ui.NewMemoFunc(t.build, nil)
	return t
}

func (t *Tree) Expanded() []string {
	return slices.Sorted(slices.Values(t.open.PeekKeys()))
}

func (t *Tree) TopRow() int {
	if t.list == nil {
		return t.top
	}
	if first, last := t.list.Visible(); last > first {
		t.top = first
	}
	return t.top
}

func (t *Tree) ScrollToRow(row int) {
	if row > 0 {
		t.top = row
		if t.list != nil {
			t.list.ScrollTo(row, s.Start)
		}
	}
}

func (t *Tree) IsDir(p string) bool {
	return t.isDir[p]
}

func (t *Tree) invalidated() {
	t.gen.Set(t.gen.Peek() + 1)
}

func (t *Tree) build() snapshot {
	t.gen.Get()
	sn := snapshot{kids: map[string][]node{}, index: make(map[string]int, t.shownHint), order: make([]*node, 0, t.shownHint)}
	sn.roots = t.nodes(t.Root)
	var walk func(nodes []node)
	walk = func(nodes []node) {
		for i := range nodes {
			n := &nodes[i]
			sn.index[n.path] = len(sn.order)
			sn.order = append(sn.order, n)
			if !n.dir {
				continue
			}
			if !t.open.Has(n.path) {
				sn.kids[n.path] = []node{}
				continue
			}
			kids := t.nodes(n.path)
			sn.kids[n.path] = kids
			walk(kids)
		}
	}
	walk(sn.roots)
	t.shownHint = len(sn.order)
	sn.rootErr = t.rootErr
	return sn
}

func (t *Tree) nodes(dir string) []node {
	rows := t.visibleRows(dir)
	ph := t.placeholderPath()
	out := make([]node, len(rows))
	for i, p := range rows {
		out[i] = node{path: p, name: t.name(p), dir: t.isDir[p], placeholder: p == ph}
	}
	return out
}

func (t *Tree) children(p string) []string {
	if !t.isDir[p] {
		return nil
	}
	if kids, ok := t.dirs[p]; ok {
		return kids
	}
	kids := t.read(p)
	t.dirs[p] = kids
	return kids
}

func (t *Tree) rows(p string) []string {
	kids := t.children(p)
	if e := t.edit.Get(); e != nil && e.create && e.path == p {
		return append([]string{placeholder(e)}, kids...)
	}
	return kids
}

func (t *Tree) visibleRows(p string) []string {
	rows := t.rows(p)
	if rows == nil {
		return nil
	}
	q, ph := t.filter(), t.placeholderPath()
	out := make([]string, 0, len(rows))
	for _, r := range rows {
		if r = t.compact(r); !t.hidden(q, ph, r) {
			out = append(out, r)
		}
	}
	return out
}

func (t *Tree) compact(p string) string {
	top := p
	for t.isDir[p] {
		if e := t.edit.Get(); e != nil && e.create && e.path == p {
			break
		}
		kids := t.children(p)
		if len(kids) != 1 || !t.isDir[kids[0]] {
			break
		}
		p = kids[0]
	}
	if p == top {
		delete(t.chainTop, p)
		return p
	}
	t.chainTop[p] = top
	return p
}

func (t *Tree) name(p string) string {
	top, ok := t.chainTop[p]
	if !ok {
		return filepath.Base(p)
	}
	rel, err := filepath.Rel(filepath.Dir(top), p)
	if err != nil {
		return filepath.Base(p)
	}
	return filepath.ToSlash(rel)
}

func placeholder(e *edit) string {
	return filepath.Join(e.path, newEntryName)
}

func (t *Tree) placeholderPath() string {
	if e := t.edit.Get(); e != nil && e.create {
		return placeholder(e)
	}
	return ""
}

func (t *Tree) read(dir string) []string {
	entries, err := os.ReadDir(dir)
	if dir == t.Root {
		t.rootErr = err
	}
	if err != nil {
		return []string{}
	}
	type item struct {
		path string
		dir  bool
	}
	items := make([]item, 0, len(entries))
	for _, e := range entries {
		p := filepath.Join(dir, e.Name())
		if t.Hidden != nil && t.Hidden(p) {
			continue
		}
		isDir := e.IsDir()
		if e.Type()&os.ModeSymlink != 0 {
			if info, err := os.Stat(p); err == nil {
				isDir = info.IsDir()
			}
		}
		t.isDir[p] = isDir
		items = append(items, item{p, isDir})
	}
	slices.SortFunc(items, func(a, b item) int {
		if a.dir != b.dir {
			if a.dir {
				return -1
			}
			return 1
		}
		an, bn := filepath.Base(a.path), filepath.Base(b.path)
		return cmp.Or(strings.Compare(strings.ToLower(an), strings.ToLower(bn)), strings.Compare(an, bn))
	})
	out := make([]string, len(items))
	for i, it := range items {
		out[i] = it.path
	}
	return out
}

func (t *Tree) Invalidate(dir string) {
	for p := range t.dirs {
		if fsutil.Within(dir, p) {
			delete(t.dirs, p)
		}
	}
	t.invalidated()
}

func (t *Tree) InvalidateAll() {
	clear(t.dirs)
	t.invalidated()
}

func (t *Tree) Selected() string {
	p := t.chosen.Get()
	sn := t.shown.Get()
	if i, ok := sn.index[p]; ok && !sn.order[i].placeholder {
		return p
	}
	return ""
}

func (t *Tree) SelectedPaths() []string {
	var out []string
	for _, n := range t.shown.Get().order {
		if !n.placeholder && t.selection.Has(n.path) {
			out = append(out, n.path)
		}
	}
	if len(out) == 0 {
		if p := t.Selected(); p != "" {
			return []string{p}
		}
	}
	return outermost(out)
}

func (t *Tree) Targets(p string) []string {
	if t.selection.Has(p) {
		return t.SelectedPaths()
	}
	return []string{p}
}

func outermost(paths []string) []string {
	all := slices.Clone(paths)
	return slices.DeleteFunc(paths, func(p string) bool {
		return slices.ContainsFunc(all, func(q string) bool { return q != p && fsutil.Within(q, p) })
	})
}

func (t *Tree) choose(p string) {
	t.chosen.Set(p)
	t.selection.Replace(p)
}

func (t *Tree) Reveal(p string) {
	for dir := filepath.Dir(p); fsutil.Within(t.Root, dir) && dir != t.Root; dir = filepath.Dir(dir) {
		t.open.Add(dir)
		t.isDir[dir] = true
	}
	t.invalidated()
	t.pending.Set(p)
}

func (t *Tree) Expand(dir string) {
	if dir == t.Root || !fsutil.Within(t.Root, dir) {
		return
	}
	t.Reveal(dir)
	t.open.Add(dir)
	t.isDir[dir] = true
}

func (t *Tree) CollapseAll() {
	t.open.Clear()
	t.invalidated()
}

func (t *Tree) SetIgnored(s Ignored) {
	t.ignored.Set(s)
}

func (t *Tree) IsIgnored(p string) bool {
	rel, ok := t.relOf(p)
	return ok && t.ignored.Get().Has(rel)
}

func (t *Tree) relOf(p string) (string, bool) {
	sep := string(filepath.Separator)
	if rest, ok := strings.CutPrefix(p, t.Root); ok {
		if sub, cut := strings.CutPrefix(rest, sep); (cut || strings.HasSuffix(t.Root, sep)) && !strings.Contains(sub, "..") {
			return filepath.ToSlash(sub), sub != ""
		}
	}
	rel, err := filepath.Rel(t.Root, p)
	if err != nil || !filepath.IsLocal(rel) {
		return "", false
	}
	return filepath.ToSlash(rel), true
}

func (t *Tree) SetClipboard(paths []string, cut bool) {
	t.clip.Set(clipboard{paths: slices.Clone(paths), cut: cut})
}

func (t *Tree) Clipboard() ([]string, bool) {
	c := t.clip.Get()
	return c.paths, c.cut
}

func (t *Tree) ClearClipboard() {
	t.clip.Set(clipboard{})
}

func (t *Tree) isCut(p string) bool {
	c := t.clip.Get()
	return c.cut && slices.Contains(c.paths, p)
}

func (t *Tree) StartRename(p string) {
	if p == "" || p == t.Root {
		return
	}
	t.endEdit(false)
	t.edit.Set(&edit{path: p, value: ui.NewSignal(filepath.Base(p)), err: ui.NewSignal("")})
	t.pending.Set(p)
}

func (t *Tree) StartCreate(dir string, folder, returnFocus bool) {
	t.endEdit(false)
	if dir != t.Root {
		t.Expand(dir)
	}
	t.isDir[dir] = true
	e := &edit{path: dir, create: true, folder: folder, returnFocus: returnFocus, value: ui.NewSignal(""), err: ui.NewSignal("")}
	t.edit.Set(e)
	t.invalidated()
	t.pending.Set(placeholder(e))
}

func (t *Tree) Editing() bool {
	return t.edit.Get() != nil
}

func (t *Tree) CancelEdit() {
	t.endEdit(true)
}

func (t *Tree) endEdit(focus bool) {
	if t.edit.Peek() == nil {
		return
	}
	t.edit.Set(nil)
	if focus {
		t.wantFocus.Set(true)
	}
}
