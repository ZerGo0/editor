package action

import (
	"github.com/ZerGo0/editor/internal/design/token"
	"github.com/ZerGo0/editor/internal/icons"
	s "github.com/egoist/mygo/style"
	"github.com/egoist/mygo/ui"
)

type Option[T comparable] struct {
	Value T
	Label string
}

type SelectOptions struct {
	Disabled func() bool
	ID       string
	Width    token.Size
}

var (
	selectPlacement = ui.Placement{Offset: token.OffsetPopover.Px()}
	triggerShape    = s.Of(s.Height(token.ControlHeight.Px()), s.Padding(0, token.PadControlEnd.Px(), 0, token.PadControlX.Px()), s.Gap(token.GapInline.Px()),
		s.Align(s.Center), s.Radius(token.RadiusControl.Px()), s.BorderWidth(token.BorderWidth.Px()), s.NoShrink(true))
	optionShape = s.Of(s.Height(token.RowHeight.Px()), s.Padding(0, token.PadControlX.Px()), s.Align(s.Center), s.Radius(token.RadiusInline.Px()))
)

func Select[T comparable, L []Option[T] | func() []Option[T]](label string, selected *ui.Signal[T], options L, o SelectOptions) ui.Element {
	p := token.Of()
	list := optionList[T](options)
	open := ui.NewSignal(false)
	closeWhenInactive(open)
	sel := ui.SelectBaseOpen(selected, open)
	current := func() string {
		v := selected.Get()
		for _, opt := range list() {
			if opt.Value == v {
				return opt.Label
			}
		}
		return ""
	}
	trigger := selectTrigger(sel.Trigger.Key(keyOf(o.ID, label)), label, o, s.When(open, s.BorderColor(p.Accent.Focus)), func() { selectValue(p, current) })
	option := s.Of(optionShape, s.TextColor(p.Text.Primary), s.Focused(s.Background(p.Menu.Selection), s.TextColor(p.Menu.SelectionText)))
	sel.Popup(func(panel ui.Element) {
		panel.Style(s.Padding(token.PadPopover.Px()), s.Radius(token.RadiusPopover.Px()), s.Background(p.Layer.Menu),
			s.BorderWidth(token.BorderWidth.Px()), s.BorderColor(p.Menu.Border), s.ZIndex(token.LayerPopover.Z()), token.ElevationPopover.Attr(p))
		ui.ScrollView().Style(s.MaxHeight(token.RowHeight.Px()*token.QuickInputRows), s.Shrink(1), s.MinHeight(0)).Children(func() {
			ui.For(list, func(opt Option[T]) T { return opt.Value }, func(opt Option[T]) {
				sel.Item(opt.Value).Style(option).Children(func() {
					ui.Text(opt.Label).Style(token.TextBody.Attr(), s.SingleLine(true))
				})
			})
		})
	}, selectPlacement)
	return trigger
}

func optionList[T comparable, L []Option[T] | func() []Option[T]](options L) func() []Option[T] {
	if fn, ok := any(options).(func() []Option[T]); ok {
		return fn
	}
	static := any(options).([]Option[T])
	return func() []Option[T] { return static }
}

func SelectButton[V string | func() string](label string, value V, o SelectOptions) ui.Element {
	p := token.Of()
	b := ui.ButtonBase().Key(keyOf(o.ID, label)).Role(ui.RolePopUpButton).Value(value)
	return selectTrigger(b, label, o, s.Attr{}, func() { selectValue(p, value) })
}

func selectTrigger(trigger ui.Element, label string, o SelectOptions, open s.Attr, value func()) ui.Element {
	p := token.Of()
	var width s.Attr
	if o.Width.Px() > 0 {
		width = s.Width(o.Width.Px())
	}
	trigger.Style(triggerShape, s.Background(p.Layer.Input), s.BorderColor(p.Border.Input), open, width).Label(label)
	disable(trigger, o.Disabled)
	return trigger.Children(func() {
		value()
		ui.Icon(icons.ChevronDown).Style(glyphShape, s.TextColor(p.Icon), s.NoShrink(true))
	})
}

func selectValue[V string | func() string](p *token.Palette, text V) {
	ui.Text(text).Style(token.TextBody.Attr(), s.TextColor(p.Text.Primary), s.SingleLine(true), s.Grow(1), s.MinWidth(0))
}
