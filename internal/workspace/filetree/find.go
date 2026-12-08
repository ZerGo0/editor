package filetree

import (
	"strings"

	"github.com/ZerGo0/editor/internal/design/feedback"
	"github.com/ZerGo0/editor/internal/design/field"
	"github.com/ZerGo0/editor/internal/design/token"
	"github.com/ZerGo0/editor/internal/fuzzy"
	"github.com/ZerGo0/editor/internal/icons"
	s "github.com/egoist/mygo/style"
	"github.com/egoist/mygo/ui"
)

const (
	findLabel       = "Filter Files"
	findPlaceholder = "Filter"
	findCloseLabel  = "Close Filter"
	findCloseKeys   = "Esc"
	findID          = "tree-find"
	noMatchesTitle  = "No matching files"
)

var (
	findBarShape   = s.Of(s.Width(s.Fill), s.Padding(token.GapInline.Px(), token.PadRow.Px()), s.NoShrink(true))
	findInputShape = s.Of(s.Grow(1), s.MinWidth(0))
)

type finder struct {
	open  *ui.Signal[bool]
	query *ui.Signal[string]
	focus *ui.Signal[int]
}

func newFinder() finder {
	return finder{open: ui.NewSignal(false), query: ui.NewSignal(""), focus: ui.NewSignal(0)}
}

func (t *Tree) StartFind() {
	t.find.open.Set(true)
	t.find.focus.Set(t.find.focus.Peek() + 1)
}

func (t *Tree) Finding() bool {
	return t.find.open.Get()
}

func (t *Tree) closeFind() {
	t.find.open.Set(false)
	t.find.query.Set("")
	t.wantFocus.Set(true)
}

func (t *Tree) filter() string {
	if !t.find.open.Get() {
		return ""
	}
	return strings.TrimSpace(t.find.query.Get())
}

func (t *Tree) findBar() {
	ui.Row().Style(findBarShape).Children(func() {
		in := field.TextInput(findLabel, t.find.query, field.InputOptions{Placeholder: findPlaceholder, Icon: icons.Search, ID: findID, AutoFocus: true,
			Actions: []field.Action{{Icon: icons.Close, Label: findCloseLabel, Keys: findCloseKeys, Run: t.closeFind}}})
		in.OnSubmit(t.focusFirstMatch)
		in.OnShortcut(0, ui.KeyEscape, t.closeFind)
		in.OnShortcut(0, ui.KeyDown, t.focusFirstMatch)
		in.Style(findInputShape)
		ui.Watch(t.find.focus.Get, func(_, prev int) {
			if prev != 0 {
				in.Focus()
			}
		})
	})
}

func (t *Tree) focusFirstMatch() {
	t.wantFocus.Set(true)
	q := t.filter()
	for _, n := range t.shown.Peek().order {
		if _, ok := fuzzy.Find(q, n.name); ok || q == "" {
			t.choose(n.path)
			if t.list != nil {
				t.list.ScrollTo(t.shown.Peek().index[n.path], scrollNearest)
			}
			return
		}
	}
}

func (t *Tree) hidden(p string) bool {
	q := t.filter()
	if q == "" || t.isPlaceholder(p) {
		return false
	}
	if _, ok := fuzzy.Find(q, t.name(p)); ok {
		return false
	}
	return !t.isDir[p] || !t.open.Has(p) || len(t.visibleRows(p)) == 0
}

func (t *Tree) matches(name string) []int {
	q := t.filter()
	if q == "" {
		return nil
	}
	m, _ := fuzzy.Find(q, name)
	return m.Positions
}

func (t *Tree) noMatches() {
	feedback.Empty(feedback.EmptyOptions{Icon: icons.Filter, Title: noMatchesTitle})
}
