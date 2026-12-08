package insights

import (
	"fmt"
	"path/filepath"
	"slices"
	"strings"

	"github.com/ZerGo0/editor/internal/design/feedback"
	"github.com/ZerGo0/editor/internal/design/list"
	"github.com/ZerGo0/editor/internal/design/token"
	"github.com/ZerGo0/editor/internal/icons"
	s "github.com/egoist/mygo/style"
	"github.com/egoist/mygo/ui"
)

const (
	noGroup      = -1
	filterNoHits = "No matching results"
	clearFilter  = "Clear Filter"
)

var entryIconShape = s.Of(s.Width(token.IconSize.Px()), s.Height(token.IconSize.Px()), s.NoShrink(true))

type Entry struct {
	Icon      *ui.SVG
	Tone      token.Tone
	Title     string
	Detail    string
	Line, Col int
}

type Group struct {
	Path    string
	Entries []Entry
}

type rowKey struct {
	path  string
	entry int
}

type node struct {
	key   rowKey
	count int
	entry Entry
}

type outline struct {
	roots []node
	kids  map[string][]node
}

type List struct {
	Filter    *ui.Signal[string]
	EntryMenu func(m *ui.Menu, path string, e Entry)
	open      *ui.Set[rowKey]
	chosen    *ui.Signal[rowKey]
	seen      map[string]bool
	tree      *ui.TreeElement[node, rowKey]
}

func NewList() *List {
	return &List{
		Filter: ui.NewSignal(""),
		open:   ui.NewSet[rowKey](),
		chosen: ui.NewSignal(rowKey{}),
		seen:   map[string]bool{},
	}
}

func (l *List) Focus() bool {
	if l.tree == nil {
		return false
	}
	l.tree.Focus()
	return true
}

func (l *List) CollapseAll() {
	l.open.Clear()
}

func sameGroups(a, b []Group) bool {
	return slices.EqualFunc(a, b, func(x, y Group) bool {
		return x.Path == y.Path && slices.Equal(x.Entries, y.Entries)
	})
}

func filterGroups(groups []Group, filter string) []Group {
	q := strings.ToLower(strings.TrimSpace(filter))
	if q == "" {
		return groups
	}
	var out []Group
	for _, g := range groups {
		pathMatch := strings.Contains(strings.ToLower(g.Path), q)
		kept := Group{Path: g.Path}
		for _, e := range g.Entries {
			if pathMatch || strings.Contains(strings.ToLower(e.Title), q) || strings.Contains(strings.ToLower(e.Detail), q) {
				kept.Entries = append(kept.Entries, e)
			}
		}
		if len(kept.Entries) > 0 {
			out = append(out, kept)
		}
	}
	return out
}

func outlineOf(groups []Group) outline {
	o := outline{roots: make([]node, len(groups)), kids: make(map[string][]node, len(groups))}
	for i, g := range groups {
		o.roots[i] = node{key: rowKey{path: g.Path, entry: noGroup}, count: len(g.Entries)}
		kids := make([]node, len(g.Entries))
		for j, e := range g.Entries {
			kids[j] = node{key: rowKey{path: g.Path, entry: j}, entry: e}
		}
		o.kids[g.Path] = kids
	}
	return o
}

func (o outline) node(k rowKey) (node, bool) {
	kids, ok := o.kids[k.path]
	switch {
	case !ok:
		return node{}, false
	case k.entry == noGroup:
		return node{key: k, count: len(kids)}, true
	case k.entry < 0 || k.entry >= len(kids):
		return node{}, false
	}
	return kids[k.entry], true
}

func (l *List) expandNew(o outline) {
	for _, n := range o.roots {
		if !l.seen[n.key.path] {
			l.seen[n.key.path] = true
			l.open.Add(n.key)
		}
	}
}

func (l *List) View(label, empty string, groups func() []Group, rel func(string) string, open func(path string, line, col int)) {
	all := ui.NewMemoFunc(groups, sameGroups)
	rows := ui.NewMemoFunc(func() outline { return outlineOf(filterGroups(all.Get(), l.Filter.Get())) }, nil)
	ui.WatchFunc(rows.Get, func(o, _ outline) { l.expandNew(o) }, nil)
	ui.Show(func() bool { return len(rows.Get().roots) == 0 }, func() {
		l.empty(empty, all)
	}, func() {
		l.treeView(label, rows, rel, open)
	})
}

func (l *List) treeView(label string, rows *ui.Memo[outline], rel func(string) string, open func(path string, line, col int)) {
	roots := func() []node { return rows.Get().roots }
	children := func(n node) []node {
		if n.key.entry != noGroup {
			return nil
		}
		return rows.Get().kids[n.key.path]
	}
	rowLabel := func(n node) string {
		if n.key.entry == noGroup {
			return rel(n.key.path)
		}
		return n.entry.Title
	}
	t := list.Tree(roots, func(n node) rowKey { return n.key }, children,
		list.ViewOptions[node, rowKey]{Label: label, RowLabel: rowLabel, Select: l.chosen, Expanded: l.open},
		func(n node) list.Item {
			if n.key.entry == noGroup {
				return l.groupItem(n, rel, open)
			}
			return l.entryItem(n, rel, open)
		})
	t.OnActivate(func(n node) { l.activate(n, open) })
	t.OnKey(func(k ui.KeyEvent) bool { return l.shortcut(k, rows.Peek(), rel, open) })
	l.tree = t
	ui.OnCleanup(func() {
		if l.tree == t {
			l.tree = nil
		}
	})
}

func (l *List) empty(empty string, all *ui.Memo[[]Group]) {
	ui.DynamicOn(func() bool { return l.Filter.Get() != "" && len(all.Get()) > 0 }, func(filtered bool) {
		if !filtered {
			feedback.Empty(feedback.EmptyOptions{Message: empty})
			return
		}
		feedback.Empty(feedback.EmptyOptions{Message: filterNoHits, Link: clearFilter, OnLink: func() { l.Filter.Set("") }})
	})
}

func (l *List) shortcut(k ui.KeyEvent, o outline, rel func(string) string, open func(path string, line, col int)) bool {
	n, ok := o.node(l.chosen.Peek())
	if !ok {
		return false
	}
	switch {
	case k.Mods == 0 && k.Key == ui.KeySpace:
		l.activate(n, open)
	case k.Mods == ui.Cmd && k.Key == ui.KeyC:
		l.copy(n, rel, false)
	default:
		return false
	}
	return true
}

func (l *List) activate(n node, open func(path string, line, col int)) {
	if n.key.entry == noGroup {
		l.open.Toggle(n.key)
		return
	}
	open(n.key.path, n.entry.Line, n.entry.Col)
}

func (l *List) copy(n node, rel func(string) string, message bool) {
	c := ui.Current()
	if n.key.entry == noGroup {
		c.WriteClipboard(rel(n.key.path))
		return
	}
	e := n.entry
	text := e.Title
	switch {
	case !message && e.Line < 0:
		text = fmt.Sprintf("%s: %s", rel(n.key.path), e.Title)
	case !message:
		text = fmt.Sprintf("%s:%d:%d: %s", rel(n.key.path), e.Line+1, e.Col+1, e.Title)
	}
	if !message && e.Detail != "" {
		text += " (" + e.Detail + ")"
	}
	c.WriteClipboard(text)
}

func (l *List) groupItem(n node, rel func(string) string, open func(path string, line, col int)) list.Item {
	path := n.key.path
	name := filepath.Base(path)
	dir := filepath.Dir(rel(path))
	if dir == "." {
		dir = ""
	}
	return list.Item{
		Label:       name,
		Description: dir,
		Leading:     func() { icons.FileIcon(name, false, false, token.IconSize.Px()) },
		Count:       n.count,
		OnClick:     func() { l.activate(n, open) },
		Menu: func(m *ui.Menu) {
			m.Item("Open File").OnClick(func() {
				open(path, -1, 0)
			})
			m.Item("Copy Path").OnClick(func() {
				l.copy(n, rel, false)
			})
			m.Separator()
			m.Item("Collapse All").OnClick(func() {
				l.CollapseAll()
			})
		},
	}
}

func (l *List) entryItem(n node, rel func(string) string, open func(path string, line, col int)) list.Item {
	e := n.entry
	var parts []string
	if e.Detail != "" {
		parts = append(parts, e.Detail)
	}
	if e.Line >= 0 {
		parts = append(parts, fmt.Sprintf("[Ln %d, Col %d]", e.Line+1, e.Col+1))
	}
	detail := strings.Join(parts, "  ")
	it := list.Item{
		Label:       e.Title,
		Description: detail,
		OnClick:     func() { open(n.key.path, e.Line, e.Col) },
		Menu: func(m *ui.Menu) {
			m.Item("Copy").Shortcut(ui.Cmd, ui.KeyC).OnClick(func() {
				l.copy(n, rel, false)
			})
			m.Item("Copy Message").OnClick(func() {
				l.copy(n, rel, true)
			})
			if l.EntryMenu != nil {
				l.EntryMenu(m, n.key.path, e)
			}
		},
	}
	if e.Icon != nil {
		it.Leading = func() {
			ui.Icon(e.Icon).Style(entryIconShape, s.TextColor(token.Of().Tone(e.Tone))).AccessHidden(true)
		}
	}
	return it
}
