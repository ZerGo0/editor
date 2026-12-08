package pane

import (
	"strings"

	"github.com/ZerGo0/editor/internal/design/action"
	"github.com/ZerGo0/editor/internal/design/badge"
	"github.com/ZerGo0/editor/internal/design/feedback"
	"github.com/ZerGo0/editor/internal/design/token"
	"github.com/ZerGo0/editor/internal/icons"
	s "github.com/egoist/mygo/style"
	"github.com/egoist/mygo/ui"
)

type SectionOptions struct {
	Count       func() int
	Actions     func()
	ShowActions bool
	Busy        func() bool
	Border      bool
}

var (
	headerRow     = s.Of(s.Height(token.HeaderHeight.Px()), s.Width(s.Fill), s.NoShrink(true), s.Align(s.Center), s.Padding(0, token.PadRow.Px(), 0, 0), s.Gap(token.GapInline.Px()))
	headerToggle  = s.Of(s.Grow(1), s.MinWidth(0), s.Height(s.Fill), s.Align(s.Center), s.Justify(s.Start), s.Gap(token.GapTight.Px()))
	headerChevron = s.Of(s.Width(token.IconSize.Px()), s.Height(token.IconSize.Px()), s.Margin(0, 0, 0, token.GapTight.Px()), s.NoShrink(true))
	headerTitle   = s.Of(token.TextCaption.Attr(), s.FontWeight(s.Weight(token.WeightBold)), s.SingleLine(true), s.MinWidth(0), s.Shrink(1))
	revealActions = s.Of(s.Opacity(token.OpacityHidden.Value()), s.GroupHover(s.Opacity(token.OpacityFull.Value())), s.GroupFocusWithin(s.Opacity(token.OpacityFull.Value())))
	busyBar       = s.Of(s.Position(s.Absolute), s.Left(0), s.Right(0), s.Bottom(0))
	sectionColumn = s.Of(s.Width(s.Fill), s.MinHeight(0), s.Shrink(0))
	sectionOpen   = s.Of(s.Grow(1), s.Shrink(1))
	sectionBody   = s.Of(s.Width(s.Fill), s.Grow(1), s.MinHeight(0))
)

func Header(title string, open *ui.Signal[bool], o SectionOptions) ui.Element {
	return header(title, open.Get, func() { open.Set(!open.Peek()) }, o)
}

func header(title string, open func() bool, toggle func(), o SectionOptions) ui.Element {
	p := token.Of()
	row := ui.Row().Key("header:" + title).Style(headerRow).Group()
	if o.Border {
		row.Style(s.Height(token.HeaderHeight.Px()+token.BorderWidth.Px()), s.BorderWidth(token.BorderWidth.Px(), 0, 0, 0), s.BorderColor(p.Border.Section))
	}
	row.Children(func() {
		ui.ButtonBase().Key("toggle").Style(headerToggle).Role(ui.RoleDisclosure).Label(title).Expanded(open).
			FocusRingOffset(-token.FocusRingWidth.Px()).OnClick(toggle).Children(func() {
			ui.Icon(icons.ChevronRight).Style(headerChevron, s.TextColor(p.Icon), s.Rotate(func() float32 {
				if open() {
					return token.TwistieOpenAngle
				}
				return 0
			}))
			ui.Text(strings.ToUpper(title)).Style(headerTitle, s.TextColor(p.Text.Primary))
		})
		sectionActions(title, o.Actions, o.ShowActions)
		if o.Count != nil {
			ui.DynamicOn(o.Count, func(n int) {
				if n > 0 {
					badge.Count(n, badge.CountOptions{})
				}
			})
		}
		busy(title, o.Busy)
	})
	return row
}

func sectionActions(title string, actions func(), show bool) {
	if actions == nil {
		return
	}
	bar := action.Toolbar(title)
	if !show {
		bar.Style(revealActions)
	}
	bar.Children(actions)
}

func busy(title string, on func() bool) {
	if on != nil {
		ui.Show(on, func() { feedback.ProgressBar(title).Style(busyBar) })
	}
}

func Section(title string, open *ui.Signal[bool], o SectionOptions, body func()) ui.Element {
	col := ui.Column().Key(title).Style(sectionColumn, s.When(open, sectionOpen))
	col.Children(func() {
		Header(title, open, o)
		ui.Show(open, func() { ui.Column().Key("body").Style(sectionBody).Children(body) })
	})
	return col
}
