package feedback

import (
	"github.com/ZerGo0/editor/internal/design/action"
	"github.com/ZerGo0/editor/internal/design/token"
	"github.com/ZerGo0/editor/internal/icons"
	s "github.com/egoist/mygo/style"
	"github.com/egoist/mygo/ui"
)

const Indeterminate = -1

type TaskOptions struct {
	Value    func() float64
	Cancel   string
	Keys     string
	OnCancel func()
}

var (
	progressShape = s.Of(s.Height(token.ProgressHeight.Px()), s.Radius(0), s.Width(s.Fill), s.Background(s.Transparent))
	iconShape     = s.Of(s.Width(token.IconSize.Px()), s.Height(token.IconSize.Px()))
	taskShape     = s.Of(s.Width(s.Fill), s.NoShrink(true))
	taskRowShape  = s.Of(s.Width(s.Fill), s.Height(token.RowHeight.Px()), s.Padding(0, token.PadInputY.Px(), 0, token.PadView.Px()),
		s.Gap(token.GapControl.Px()), s.Align(s.Center))
)

func ProgressBar(label string) ui.Element {
	return Progress(label, Indeterminate)
}

func Progress[L ui.StringValue, V ui.FloatValue](label L, value V) ui.Element {
	p := token.Of()
	return ui.ProgressBar(value).Style(progressShape, s.TextColor(p.Accent.Base)).Label(label)
}

func Spinner(label string) ui.Element {
	p := token.Of()
	return ui.Spinner().Style(iconShape, s.TextColor(p.Text.Secondary)).Label(label)
}

func Task[L ui.StringValue](label L, o TaskOptions) ui.Element {
	p := token.Of()
	value := o.Value
	if value == nil {
		value = func() float64 { return Indeterminate }
	}
	return ui.Column().Style(taskShape).Children(func() {
		ui.Row().Style(taskRowShape).Role(ui.RoleStatus).Label(label).Children(func() {
			token.TextLabel.ApplyLine(ui.Text(label)).Style(s.TextColor(p.Text.Secondary), s.SingleLine(true), s.Grow(1), s.MinWidth(0)).AccessHidden(true)
			if o.OnCancel != nil {
				action.IconButton(icons.Close, o.Cancel, action.IconOptions{Keys: o.Keys}).OnClick(o.OnCancel)
			}
		})
		Progress(label, value)
	})
}
