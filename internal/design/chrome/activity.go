package chrome

import (
	"slices"
	"strconv"

	"github.com/ZerGo0/editor/internal/design/action"
	"github.com/ZerGo0/editor/internal/design/badge"
	"github.com/ZerGo0/editor/internal/design/token"
	s "github.com/egoist/mygo/style"
	"github.com/egoist/mygo/ui"
)

const tipSeparator = " - "

var (
	activityListShape = s.Of(s.Height(token.ActivityBarHeight.Px()), s.Padding(0, token.PadRow.Px()), s.Align(s.Center), s.Shrink(1), s.MinWidth(0))
	activityTabShape  = s.Of(s.Width(token.ActivityItem.Px()), s.Height(token.ActivityBarHeight.Px()), s.Align(s.Center), s.Justify(s.Center),
		s.NoShrink(true))
	activityIconShape      = s.Of(s.Width(token.IconSize.Px()), s.Height(token.IconSize.Px()))
	activityIndicatorShape = s.Of(s.Position(s.Absolute), s.Left(0), s.Right(0), s.Bottom(0), s.Height(token.IndicatorWidth.Px()))
	activityBadgeShape     = s.Of(s.Position(s.Absolute), s.Top(token.GapInline.Px()), s.Left(token.ActivityItem.Px()-token.BadgeSmall.Px()))
)

type Activity struct {
	Icon     *ui.SVG
	Label    string
	Keys     string
	Badge    int
	BadgeTip string
}

func ActivityBar(label string, selected *ui.Signal[int], items func() []Activity, onSelect func(i int)) ui.Element {
	p := token.Of()
	all := ui.NewMemoFunc(items, slices.Equal[[]Activity])
	l := newTabList(selected, false)
	return l.host(func() int { return len(all.Get()) }, onSelect, func(list ui.Element) {
		list.Style(activityListShape).Label(label)
	}, func(tab ui.Element, i int) {
		it := ui.NewMemo(func() Activity { return itemAt(all, i) })
		active := s.TextColor(p.Bar.ActivityActive)
		tab.Style(activityTabShape, s.TextColor(p.Bar.ActivityInactive), s.Hover(active), s.Checked(active)).
			Label(func() string { return it.Get().Label }).FocusRingOffset(-token.FocusRingWidth.Px())
		action.Tooltip(tab, func() string { return activityTip(it.Get()) })
		tab.Children(func() {
			ui.DynamicOn(it.Get, func(a Activity) {
				ui.Icon(a.Icon).Style(activityIconShape).AccessHidden(true)
				if a.Badge > 0 {
					badge.Count(a.Badge, badge.CountOptions{Accent: true, Small: true}).Style(activityBadgeShape)
				}
			})
			ui.Box().Style(activityIndicatorShape, s.Background(p.Bar.ActivityIndicator), s.Invisible(func() bool { return selected.Get() != i }))
		})
	})
}

func activityTip(it Activity) string {
	tip := action.Hint(it.Label, it.Keys)
	if it.Badge <= 0 {
		return tip
	}
	return tip + tipSeparator + it.badgeText()
}

func (it Activity) badgeText() string {
	if it.BadgeTip != "" {
		return it.BadgeTip
	}
	return strconv.Itoa(it.Badge)
}
