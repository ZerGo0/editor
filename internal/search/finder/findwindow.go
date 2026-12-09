package finder

import (
	"slices"
	"strconv"
	"strings"

	"github.com/ZerGo0/editor/internal/design/action"
	"github.com/ZerGo0/editor/internal/design/feedback"
	"github.com/ZerGo0/editor/internal/design/list"
	"github.com/ZerGo0/editor/internal/design/token"
	"github.com/ZerGo0/editor/internal/icons"
	pl "github.com/ZerGo0/editor/internal/plural"
	"github.com/ZerGo0/editor/internal/search/textsearch"
	s "github.com/egoist/mygo/style"
	"github.com/egoist/mygo/ui"
)

var (
	findViewShape = s.Of(s.Grow(1), s.Width(s.Fill), s.MinHeight(0))
	summaryShape  = s.Of(s.Width(s.Fill), s.Padding(token.PadInputY.Px(), token.PadRow.Px()))
)

const (
	findListLabel  = "Find results"
	expandAllLabel = "Expand All"
	collapseLabel  = "Collapse All"
	clearLabel     = "Clear Results"
	searchingLabel = "Searching..."
)

type findRow struct {
	file  *FileNode
	match int
	open  bool
}

type findKey struct {
	file  *FileNode
	match int
}

func (r findRow) key() findKey { return findKey{file: r.file, match: r.match} }

type FindWindow struct {
	env       Env
	res       *ui.Signal[FindResults]
	collapsed map[string]bool
	rows      *ui.Signal[[]findRow]
	selected  *ui.Signal[findKey]
	cursor    findKey
	hasCursor bool
}

func NewFindWindow(env Env) *FindWindow {
	return &FindWindow{env: env, res: ui.NewSignalFunc(FindResults{}, nil), collapsed: map[string]bool{},
		rows: ui.NewSignalFunc[[]findRow](nil, slices.Equal), selected: ui.NewSignal(findKey{})}
}

func (f *FindWindow) Show(res FindResults) {
	f.collapsed = map[string]bool{}
	f.hasCursor = false
	f.res.Set(res)
	f.selected.Set(findKey{})
	f.build()
}

func (f *FindWindow) Clear() {
	f.Show(FindResults{})
}

func (f *FindWindow) Count() int {
	return f.res.Get().Total
}

func (f *FindWindow) build() {
	var rows []findRow
	for _, file := range f.res.Peek().Files {
		open := !f.collapsed[file.Path]
		rows = append(rows, findRow{file: file, match: -1, open: open})
		if !open {
			continue
		}
		for i := range file.Matches {
			rows = append(rows, findRow{file: file, match: i})
		}
	}
	f.rows.Set(rows)
}

func (f *FindWindow) setAllCollapsed(collapsed bool) {
	f.collapsed = map[string]bool{}
	if collapsed {
		for _, file := range f.res.Peek().Files {
			f.collapsed[file.Path] = true
		}
	}
	f.build()
}

func (f *FindWindow) toggle(file *FileNode) {
	f.collapsed[file.Path] = !f.collapsed[file.Path]
	f.build()
}

func (f *FindWindow) openRow(r findRow) {
	f.openRowWith(r, OpenOptions{Preview: true, Focus: true})
}

func (f *FindWindow) openRowWith(r findRow, o OpenOptions) {
	f.cursor, f.hasCursor = r.key(), true
	f.env.open(r.file.location(r.match), o)
}

func (f *FindWindow) empty() bool {
	return len(f.res.Get().Files) == 0
}

func (f *FindWindow) Actions() {
	action.IconButton(icons.ExpandAll, expandAllLabel, action.IconOptions{Disabled: f.empty}).OnClick(func() { f.setAllCollapsed(false) })
	action.IconButton(icons.CollapseAll, collapseLabel, action.IconOptions{Disabled: f.empty}).OnClick(func() { f.setAllCollapsed(true) })
	action.IconButton(icons.ClearAll, clearLabel, action.IconOptions{Disabled: f.empty}).OnClick(f.Clear)
}

func (f *FindWindow) View() {
	p := token.Of()
	ui.Column().Style(findViewShape).Children(func() {
		ui.Show(func() bool { return f.res.Get().Title != "" }, func() {
			ui.Row().Style(summaryShape).Children(func() {
				token.TextLabel.Apply(ui.Text(f.summary)).Style(s.TextColor(p.Text.Secondary), s.SingleLine(true)).Role(ui.RoleStatus)
			})
		})
		list.View(f.rows, findRow.key, list.ViewOptions[findRow, findKey]{Label: findListLabel, Tree: true, Empty: f.emptyState, Select: f.selected},
			func(r findRow) list.Item { return f.item(p, r) })
	})
}

func (f *FindWindow) summary() string {
	res := f.res.Get()
	if len(res.Files) == 0 {
		return res.Title
	}
	if res.Total == len(res.Files) {
		return res.Title + " · " + plural(res.Total, "file")
	}
	return res.Title + " · " + plural(res.Total, "match") + " in " + plural(len(res.Files), "file")
}

func plural(n int, noun string) string {
	if noun == "match" {
		return pl.Count(n, noun, "matches")
	}
	return pl.Count(n, noun, noun+"s")
}

func (f *FindWindow) emptyState() {
	ui.DynamicOn(func() bool { return f.res.Get().Busy }, func(busy bool) {
		if busy {
			f.skeleton()
			return
		}
		feedback.Empty(feedback.EmptyOptions{Icon: icons.Search, Title: "No results to show", Message: "Choose Open in Find Window in Search Everywhere to keep its results here."})
	})
}

func (f *FindWindow) rowMenu(r findRow) func(m *ui.Menu) {
	c := ui.Current()
	return func(m *ui.Menu) {
		m.Item("Open").OnClick(func() {
			f.openRow(r)
		})
		m.Item("Open to the Side").OnClick(func() {
			f.openRowWith(r, OpenOptions{Focus: true, Side: true})
		})
		m.Separator()
		m.Item("Copy").Disabled(r.match < 0).OnClick(func() {
			c.WriteClipboard(strings.TrimSpace(r.file.Matches[r.match].Preview))
		})
		m.Item("Copy Path").OnClick(func() {
			c.WriteClipboard(r.file.Path)
		})
	}
}

func (f *FindWindow) item(p *token.Palette, r findRow) list.Item {
	if r.match < 0 {
		file := r.file
		it := FileItem(file)
		it.Menu = f.rowMenu(r)
		if len(file.Matches) > 0 {
			it.Branch, it.Open = true, r.open
			it.OnClick = func() { f.toggle(file) }
			it.OnDoubleClick = func() { f.openRow(r) }
			return it
		}
		it.OnClick = func() { f.openRow(r) }
		return it
	}
	it := MatchItem(p, r.file.Matches[r.match])
	it.OnClick = func() { f.openRow(r) }
	it.Menu = f.rowMenu(r)
	return it
}

func (f *FindWindow) skeleton() {
	p := token.Of()
	file := &FileNode{Name: feedback.Placeholder(0, 1), Dir: feedback.Placeholder(1, 1), Matches: make([]textsearch.Match, list.SkeletonRows-1)}
	list.Skeleton(searchingLabel, list.SkeletonRows, func(i int) list.Item {
		if i == 0 {
			it := FileItem(file)
			it.Branch, it.Open = true, true
			return it
		}
		return MatchItem(p, textsearch.Match{Preview: feedback.Placeholder(i, placeholderLineWords+i%placeholderLineWords), Start: textsearch.Pos{Line: i}})
	})
}

func FileItem(file *FileNode) list.Item {
	return list.Item{Label: file.Name, Description: file.Dir, Leading: icons.FileLeading(file.Name, false, false), Count: len(file.Matches), Strong: true}
}

func MatchItem(p *token.Palette, m textsearch.Match) list.Item {
	return list.Item{Label: lineLabel(m), Depth: 1, Description: "line " + strconv.Itoa(m.Start.Line+1),
		Rich: func(s list.Style) []ui.Span { return matchSpans(p, s, m, "", false) }}
}

func (f *FindWindow) targets() []findRow {
	var out []findRow
	for _, file := range f.res.Peek().Files {
		if len(file.Matches) == 0 {
			out = append(out, findRow{file: file, match: -1})
			continue
		}
		for i := range file.Matches {
			out = append(out, findRow{file: file, match: i})
		}
	}
	return out
}

func (f *FindWindow) Next() { f.step(1) }

func (f *FindWindow) Prev() { f.step(-1) }

func (f *FindWindow) step(dir int) {
	targets := f.targets()
	if len(targets) == 0 {
		return
	}
	at := -1
	if f.hasCursor {
		for i, t := range targets {
			if t.key() == f.cursor {
				at = i
				break
			}
		}
	}
	switch {
	case at < 0 && dir > 0:
		at = 0
	case at < 0:
		at = len(targets) - 1
	default:
		at = (at + dir + len(targets)) % len(targets)
	}
	target := targets[at]
	delete(f.collapsed, target.file.Path)
	f.build()
	f.openRow(target)
}
