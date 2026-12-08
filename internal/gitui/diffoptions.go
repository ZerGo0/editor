package gitui

import (
	"github.com/ZerGo0/editor/internal/design/action"
	"github.com/ZerGo0/editor/internal/design/feedback"
	"github.com/ZerGo0/editor/internal/design/token"
	"github.com/ZerGo0/editor/internal/git"
	"github.com/ZerGo0/editor/internal/git/diffmode"
	"github.com/ZerGo0/editor/internal/icons"
	"github.com/ZerGo0/editor/internal/multidiff"
	s "github.com/egoist/mygo/style"
	"github.com/egoist/mygo/ui"
	"github.com/egoist/mygo/ui/editor"
)

type diffOptions struct {
	layout        int
	layoutSet     bool
	inline        editor.DiffInline
	expandAll     bool
	hideNumbers   bool
	whitespaceSet bool
	movesSet      bool
	version       *ui.Signal[int]
}

var inlineModes = []struct {
	mode  editor.DiffInline
	label string
}{
	{editor.DiffInlineWordAlt, "Highlight Words"},
	{editor.DiffInlineWordLine, "Highlight Changed Span"},
	{editor.DiffInlineChar, "Highlight Characters"},
	{editor.DiffInlineNone, "Highlight Lines Only"},
}

func (g *Git) initDiffViews() {
	g.diffOpts.version = ui.NewSignal(0)
	g.caret.rev = ui.NewSignal(0)
	g.baseRev = ui.NewSignal(0)
	g.change = newChangeState()
	g.rebase = newRebaseState()
	g.conflicts = newConflictsState()
}

func (o *diffOptions) changed() {
	o.version.Set(o.version.Peek() + 1)
}

func (o diffOptions) apply(d *editor.DiffState) {
	d.Inline = o.inline
	d.ExpandUnchanged = o.expandAll
	d.NoLineNumbers = o.hideNumbers
}

func (g *Git) followDiffOptions(d *editor.DiffState) {
	ui.Watch(g.diffOpts.version.Get, func(int, int) {
		g.diffOpts.apply(d)
		d.Refresh()
	})
}

func (g *Git) followDiffChoice(layout func() int) {
	first := true
	ui.Watch(func() diffChoice { return currentDiffChoice(layout()) }, func(_, before diffChoice) {
		if first {
			first = false
			return
		}
		g.noteDiffChoice(before, layout())
	})
}

func (g *Git) followTree(v *multidiff.View) {
	type tree struct {
		width float32
		shown bool
	}
	first := true
	ui.Watch(func() tree {
		width, shown := v.Tree()
		return tree{width, shown}
	}, func(t, _ tree) {
		if first {
			first = false
			return
		}
		g.layout.TreeWidth, g.layout.TreeHidden = t.width, !t.shown
	})
}

func (g *Git) wraps(path string) bool {
	g.diffOpts.version.Get()
	var configured editor.DiffState
	g.h.ConfigureDiff(&configured, path)
	return configured.Wrap
}

func (g *Git) diffOptionsButton() {
	action.MenuIconButton(icons.More, "Diff Options", action.IconOptions{}, func(m *ui.Menu) {
		o := &g.diffOpts
		for _, im := range inlineModes {
			m.Item(im.label).Radio(o.inline == im.mode).OnClick(func() {
				o.inline = im.mode
				o.changed()
				g.saveDiffPrefs()
			})
		}
		m.Separator()
		m.Item("Collapse Unchanged Fragments").Checked(!o.expandAll).OnClick(func() {
			o.expandAll = !o.expandAll
			o.changed()
			g.saveDiffPrefs()
		})
		m.Item("Wrap Lines").Checked(g.wraps("")).Disabled(g.toggleWrap == nil).OnClick(func() {
			g.toggleWrap()
			o.changed()
		})
		m.Item("Show Line Numbers").Checked(!o.hideNumbers).OnClick(func() {
			o.hideNumbers = !o.hideNumbers
			o.changed()
			g.saveDiffPrefs()
		})
	})
}

func diffModeControls(engine func() *diffmode.Engine) {
	options := make([]action.Option[git.WhitespaceMode], 0, len(diffmode.WhitespaceChoices))
	for _, choice := range diffmode.WhitespaceChoices {
		options = append(options, action.Option[git.WhitespaceMode]{Value: choice.Mode, Label: choice.Label})
	}
	action.Select("Ignore Whitespace", diffmode.Session.Whitespace, options, action.SelectOptions{ID: "diff-whitespace"})
	action.Checkbox("Show Moved Code", diffmode.Session.ShowMoves, action.ChoiceOptions{ID: "diff-show-moves"}).Style(s.MinHeight(token.HitTargetMin.Px()))
	ui.DynamicOn(engine, func(e *diffmode.Engine) {
		if e == nil {
			return
		}
		p := token.Of()
		ui.Show(e.Busy, func() { feedback.Spinner("Comparing") })
		ui.Show(func() bool { return e.Notice() != "" }, func() {
			token.TextLabel.Apply(ui.Text(e.Notice)).Style(s.TextColor(p.Severity.Warning), s.SingleLine(true), s.Shrink(1), s.MinWidth(0))
		})
	})
}
