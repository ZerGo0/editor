package field

import (
	"github.com/ZerGo0/editor/internal/design/action"
	"github.com/ZerGo0/editor/internal/design/token"
	s "github.com/egoist/mygo/style"
	"github.com/egoist/mygo/ui"
)

type Toggle struct {
	Icon  *ui.SVG
	Label string
	Keys  string
	On    *ui.Signal[bool]
}

type Action struct {
	Icon     *ui.SVG
	Label    string
	Keys     string
	Disabled func() bool
	Run      func()
}

type frame struct {
	label    string
	error    func() string
	leading  *ui.SVG
	toggles  []Toggle
	actions  []Action
	trailing func()
	disabled func() bool
}

var (
	boxShape = s.Of(s.Width(s.Fill), s.MinHeight(token.ControlHeight.Px()), s.Radius(token.RadiusControl.Px()),
		s.Padding(0, token.PadInputEnd.Px(), 0, 0), s.Gap(token.GapTight.Px()), s.BorderWidth(token.BorderWidth.Px()))
	leadingShape = s.Of(s.Width(token.IconSize.Px()), s.Height(token.IconSize.Px()), s.NoShrink(true))
	inputShape   = s.Of(token.TextBody.Attr(), s.Grow(1), s.MinWidth(0), s.Padding(token.PadInputY.Px(), token.PadInputX.Px()))
	errorShape   = s.Of(s.Width(s.Fill), s.Padding(token.PadInputY.Px(), token.PadInputX.Px()), s.BorderWidth(token.BorderWidth.Px()),
		s.Radius(0, 0, token.RadiusControl.Px(), token.RadiusControl.Px()))
	errorTextShape = s.Of(token.TextLabel.Attr(), s.Grow(1), s.MinWidth(0))
)

func (f frame) build(p *token.Palette, multiline bool, input func() ui.Element) {
	align := s.Center
	if multiline {
		align = s.Start
	}
	ui.Column().Style(s.Width(s.Fill), s.Gap(0)).Children(func() {
		var in ui.Element
		box := ui.Row().Style(boxShape, s.Background(p.Layer.Input), s.Align(align))
		if f.disabled != nil {
			box.Disabled(f.disabled)
		}
		box.Children(func() {
			if f.leading != nil {
				ui.Icon(f.leading).Style(leadingShape, s.TextColor(p.Text.Secondary), s.Margin(firstLineTop(token.IconSize, multiline), 0, 0, token.PadInputX.Px())).AccessHidden(true)
			}
			in = input().Style(inputShape, s.TextColor(p.Text.Primary), s.PlaceholderColor(p.Text.Muted), s.CaretColor(p.Text.Primary)).FocusRing(false).Label(f.label)
			if f.trailing != nil {
				f.trailing()
			}
			for _, t := range f.toggles {
				action.ToggleIconButton(t.Icon, t.Label, t.On, action.IconOptions{Keys: t.Keys, KeepFocus: true}).Style(s.Margin(firstLineTop(token.ToggleSize, multiline), 0, 0, 0))
			}
			for _, a := range f.actions {
				b := action.IconButton(a.Icon, a.Label, action.IconOptions{Keys: a.Keys, Disabled: a.Disabled, KeepFocus: true}).Style(s.Margin(firstLineTop(token.IconButtonSize, multiline), 0, 0, 0))
				if a.Run != nil {
					b.OnClick(a.Run)
				}
			}
		})
		failed := func() bool { return f.error != nil && f.error() != "" }
		box.Style(s.BorderColor(func() s.Color {
			switch {
			case failed():
				return p.Severity.ErrorBorder
			case in.Focused():
				return p.Accent.Focus
			}
			return p.Border.Input
		}))
		if f.error == nil {
			return
		}
		in.Invalid(failed)
		msg := ui.Row().Style(errorShape, s.Background(p.Severity.ErrorBackground), s.BorderColor(p.Severity.ErrorBorder)).
			Role(ui.RoleAlert).Label(f.error).Hidden(func() bool { return !failed() })
		msg.Children(func() {
			ui.Text(f.error).Style(errorTextShape, s.TextColor(p.Text.Primary)).AccessHidden(true)
		})
		in.ErrorMessage(msg)
	})
}

func firstLineTop(size token.Size, multiline bool) float32 {
	if !multiline {
		return 0
	}
	return (token.ControlHeight.Px() - 2*token.BorderWidth.Px() - size.Px()) / 2
}
