package multidiff

import (
	"fmt"
	"path"
	"strconv"
	"strings"

	"github.com/ZerGo0/editor/internal/design/feedback"
	"github.com/ZerGo0/editor/internal/design/field"
	"github.com/ZerGo0/editor/internal/design/list"
	"github.com/ZerGo0/editor/internal/design/token"
	"github.com/ZerGo0/editor/internal/icons"
	s "github.com/egoist/mygo/style"
	"github.com/egoist/mygo/ui"
)

const (
	treeLabel   = "Changed Files"
	filterLabel = "Filter Files"
)

var (
	filterRowShape = s.Of(s.Width(s.Fill), s.Padding(token.GapInline.Px(), token.PadRow.Px()), s.NoShrink(true))
	filterShape    = s.Of(s.Grow(1), s.MinWidth(0))
)

type treeRow struct {
	key     string
	name    string
	path    string
	depth   int
	dir     bool
	section bool
	open    bool
	muted   bool
	entry   int
	gen     uint64
}

const sectionPathPrefix = "\x00"

type treeKey struct {
	rev, toggles uint64
	filter       string
}

type treeState struct {
	shown   *ui.Signal[bool]
	forced  *ui.Signal[bool]
	width   *ui.Signal[float32]
	filter  *ui.Signal[string]
	closed  map[string]bool
	toggles *ui.Signal[uint64]
	sel     *ui.Signal[string]
	list    *ui.ListElement[treeRow, string]
	built   treeKey
	rows    []treeRow
	fileRow map[string]string
}

func newTree() treeState {
	return treeState{
		shown: ui.NewSignal(true), forced: ui.NewSignal(false), width: ui.NewSignal(token.SidebarMinWidth.Px()),
		filter: ui.NewSignal(""), closed: map[string]bool{}, toggles: ui.NewSignal[uint64](0), sel: ui.NewSignal(""),
	}
}

type treeNode struct {
	name  string
	path  string
	dirs  []*treeNode
	files []int
}

func (n *treeNode) dir(name string) *treeNode {
	for _, d := range n.dirs {
		if d.name == name {
			return d
		}
	}
	d := &treeNode{name: name, path: path.Join(n.path, name)}
	n.dirs = append(n.dirs, d)
	return d
}

func (v *View) treeRows() []treeRow {
	t := &v.tree
	key := treeKey{rev: v.rev.Get(), toggles: t.toggles.Get(), filter: t.filter.Get()}
	if t.fileRow == nil || key != t.built {
		v.buildTree(key.filter)
		t.built = key
	}
	return t.rows
}

func (v *View) buildTree(filter string) {
	t := &v.tree
	t.rows = nil
	t.fileRow = map[string]string{}
	groups := v.treeGroups(strings.ToLower(filter))
	for gi, g := range groups {
		depth := 0
		if len(groups) > 1 && g.section >= 0 {
			sec := &v.entries[g.section]
			p := sectionPathPrefix + sec.Key
			open := !t.closed[p]
			t.rows = append(t.rows, treeRow{key: p, name: sec.Title, path: p, dir: true, section: true, open: open, entry: g.section, gen: v.gen})
			if !open {
				continue
			}
			depth = 1
		}
		v.flattenTree(g.root, depth, strconv.Itoa(gi))
	}
}

type treeGroup struct {
	section int
	root    *treeNode
}

func (v *View) treeGroups(needle string) []treeGroup {
	var groups []treeGroup
	cur := treeGroup{section: -1, root: &treeNode{}}
	flush := func() {
		if len(cur.root.dirs) > 0 || len(cur.root.files) > 0 {
			groups = append(groups, cur)
		}
	}
	for i := range v.entries {
		e := &v.entries[i]
		if !e.isFile() {
			flush()
			cur = treeGroup{section: i, root: &treeNode{}}
			continue
		}
		if needle != "" && !strings.Contains(strings.ToLower(e.Path), needle) {
			continue
		}
		n := cur.root
		if dir := path.Dir(e.Path); dir != "." {
			for _, part := range strings.Split(dir, "/") {
				n = n.dir(part)
			}
		}
		n.files = append(n.files, i)
	}
	flush()
	return groups
}

func (v *View) flattenTree(n *treeNode, depth int, group string) {
	t := &v.tree
	for _, d := range n.dirs {
		name := d.name
		for len(d.dirs) == 1 && len(d.files) == 0 {
			d = d.dirs[0]
			name += "/" + d.name
		}
		open := !t.closed[d.path]
		t.rows = append(t.rows, treeRow{key: "d:" + group + ":" + d.path, name: name, path: d.path, depth: depth, dir: true, open: open, entry: -1})
		if open {
			v.flattenTree(d, depth+1, group)
		}
	}
	for _, i := range n.files {
		e := &v.entries[i]
		key := "f:" + e.Key
		t.fileRow[e.Key] = key
		t.rows = append(t.rows, treeRow{key: key, name: path.Base(e.Path), path: e.Path, depth: depth, muted: v.viewed(e), entry: i, gen: v.gen})
	}
}

func (v *View) topRow() string {
	v.treeRows()
	top := v.top.Get()
	if top < 0 || top >= len(v.entries) {
		return ""
	}
	return v.tree.fileRow[v.entries[top].Key]
}

func (v *View) sidebar() {
	t := &v.tree
	p := token.Of()
	ui.Column().Key("multidiff-tree").Style(fillShape, s.Background(p.Layer.SideBar)).Children(func() {
		ui.Row().Style(filterRowShape).Children(func() {
			field.SearchInput(filterLabel, t.filter, field.SearchOptions{Placeholder: "Filter files", ID: "tree-filter"}).Style(filterShape)
		})
		l := list.View(v.treeRows, func(r treeRow) string { return r.key }, list.ViewOptions[treeRow, string]{
			Label: treeLabel, Tree: true, Guides: true, Select: t.sel,
			Empty: func() { feedback.Empty(feedback.EmptyOptions{Icon: icons.Filter, Title: "No matching files"}) },
		}, v.treeItem)
		t.list = l
		ui.OnCleanup(func() {
			if t.list == l {
				t.list = nil
			}
		})
		ui.Watch(t.filter.Get, func(_, _ string) { l.ScrollTo(0, s.Start) })
		ui.WatchFunc(func() string {
			t.sel.Get()
			return v.topRow()
		}, func(key, _ string) { t.sel.Set(key) }, nil)
	})
}

func (v *View) toggleTreeRow(p string) {
	v.tree.closed[p] = !v.tree.closed[p]
	bump(v.tree.toggles)
}

func (v *View) treeItem(r treeRow) list.Item {
	if r.dir {
		toggle := func() { v.toggleTreeRow(r.path) }
		if r.section {
			return list.Item{Label: r.name, Depth: r.depth, Branch: true, Open: r.open, Strong: true, Tooltip: r.name, OnClick: toggle}
		}
		return list.Item{Label: r.name, Depth: r.depth, Branch: true, Open: r.open, Tooltip: r.path,
			Leading: func() { icons.FileIcon(path.Base(r.path), true, r.open, token.IconSize.Px()) },
			OnClick: toggle}
	}
	e := &v.entries[r.entry]
	it := list.Item{
		Label: r.name, Depth: r.depth, Git: e.Status, Tooltip: e.Path, Muted: r.muted,
		Leading: func() { icons.FileIcon(r.name, false, false, token.IconSize.Px()) }, LeadingWidth: token.IconSize.Px(),
		OnClick: func() { v.Reveal(e.Key) },
	}
	if e.Adds != CountUnknown {
		it.Description = fmt.Sprintf("+%d -%d", e.Adds, e.Dels)
	}
	return it
}
