package chrome

import (
	"slices"

	"github.com/ZerGo0/editor/internal/design/action"
	"github.com/ZerGo0/editor/internal/design/badge"
	"github.com/ZerGo0/editor/internal/design/token"
	s "github.com/egoist/mygo/style"
	"github.com/egoist/mygo/ui"
)

var (
	viewTabsShape      = s.Of(s.Height(s.Fill), s.NoShrink(true))
	viewTabListShape   = s.Of(s.Height(s.Fill), s.Align(s.Stretch), s.Gap(token.GapTight.Px()), s.NoShrink(true))
	viewTabShape       = s.Of(s.Height(s.Fill), s.Padding(0, token.PadControlX.Px()), s.Gap(token.GapRowIcon.Px()), s.Align(s.Center), s.NoShrink(true))
	viewIndicatorShape = s.Of(s.Position(s.Absolute), s.Left(token.PadControlX.Px()), s.Right(token.PadControlX.Px()), s.Bottom(0),
		s.Height(token.IndicatorWidth.Px()))
)

type ViewTab struct {
	Title string
	Keys  string
	Badge int
}

func ViewTabs(label string, selected *ui.Signal[int], tabs func() []ViewTab, onSelect func(i int)) ui.Element {
	p := token.Of()
	all := ui.NewMemoFunc(tabs, slices.Equal[[]ViewTab])
	l := newTabList(selected, true)
	return l.host(func() int { return len(all.Get()) }, onSelect, func(list ui.Element) {
		list.Style(viewTabListShape).Label(label)
	}, func(tab ui.Element, i int) {
		vt := ui.NewMemo(func() ViewTab { return itemAt(all, i) })
		strong := s.TextColor(p.Text.Primary)
		tab.Style(viewTabShape, s.TextColor(p.Text.Secondary), s.Hover(strong), s.Checked(strong)).
			Label(func() string { return vt.Get().Title }).FocusRingOffset(-token.FocusRingWidth.Px())
		action.Tooltip(tab, func() string { return action.Hint(vt.Get().Title, vt.Get().Keys) })
		tab.Children(func() {
			ui.DynamicOn(vt.Get, func(t ViewTab) {
				token.TextCaption.WholeText(token.TextTitle.Format(t.Title)).Style(s.SingleLine(true)).AccessHidden(true)
				if t.Badge > 0 {
					badge.Count(t.Badge, badge.CountOptions{Small: true})
				}
			})
			ui.Box().Style(viewIndicatorShape, s.Background(p.Accent.Base), s.Invisible(func() bool { return selected.Get() != i }))
		})
	}).Style(viewTabsShape)
}
