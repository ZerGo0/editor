package action

import (
	"github.com/ZerGo0/editor/internal/design/token"
	"github.com/ZerGo0/editor/internal/icons"
	s "github.com/egoist/mygo/style"
	"github.com/egoist/mygo/ui"
)

var (
	switchInset  = (token.SwitchHeight.Px() - token.SwitchKnob.Px()) / 2
	switchTravel = token.SwitchWidth.Px() - token.SwitchKnob.Px() - 2*switchInset
	choiceRow    = s.Of(s.Align(s.Center), s.MinHeight(token.HitTargetMin.Px()), s.Radius(token.RadiusInline.Px()))
	checkShape   = s.Of(s.Width(token.CheckboxSize.Px()), s.Height(token.CheckboxSize.Px()), s.Radius(token.RadiusInline.Px()),
		s.Align(s.Center), s.Justify(s.Center), s.NoShrink(true), s.BorderWidth(token.BorderWidth.Px()))
	checkGlyph = s.Of(s.Width(token.IconSizeGlyph.Px()), s.Height(token.IconSizeGlyph.Px()))
	trackShape = s.Of(s.Width(token.SwitchWidth.Px()), s.Height(token.SwitchHeight.Px()), s.Radius(token.RadiusPill.Px()), s.NoShrink(true),
		s.BorderWidth(token.BorderWidth.Px()))
	knobShape = s.Of(s.Position(s.Absolute), s.Top(switchInset), s.Left(switchInset), s.Width(token.SwitchKnob.Px()), s.Height(token.SwitchKnob.Px()),
		s.Radius(token.RadiusPill.Px()))
)

type ChoiceOptions struct {
	Description string
	Disabled    func() bool
	ID          string
}

func Checkbox(label string, checked *ui.Signal[bool], o ChoiceOptions) ui.Element {
	p := token.Of()
	row := ui.CheckboxBase(checked).Key(keyOf(o.ID, label)).Style(choiceRow, s.Gap(token.GapRowIcon.Px())).Label(label).Group()
	choiceState(row, o)
	return row.Children(func() {
		on := s.Of(s.Background(p.Accent.Base), s.BorderColor(p.Accent.Base))
		ui.Box().Style(checkShape, s.Background(p.Control.Checkbox), s.BorderColor(p.Border.Input), s.GroupHover(s.BorderColor(p.Accent.Focus)),
			s.When(checked, on, s.GroupHover(on))).Children(func() {
			ui.Show(checked, func() { ui.Icon(icons.Check).Style(checkGlyph, s.TextColor(p.Accent.Text)) })
		})
		choiceLabel(p, label)
	})
}

func Switch(label string, on *ui.Signal[bool], o ChoiceOptions) ui.Element {
	p := token.Of()
	row := ui.SwitchBase(on).Key(keyOf(o.ID, label)).Style(choiceRow, s.Gap(token.GapControl.Px())).Label(label)
	choiceState(row, o)
	return row.Children(func() {
		ui.Box().Style(trackShape, s.Background(p.Control.Secondary), s.BorderColor(p.Border.Input),
			s.When(on, s.Background(p.Accent.Base), s.BorderWidth(0))).Children(func() {
			ui.Box().Style(knobShape, s.Background(p.Accent.Text), s.When(on, s.Left(switchInset+switchTravel)))
		})
		choiceLabel(p, label)
	})
}

func choiceState(row ui.Element, o ChoiceOptions) {
	disable(row, o.Disabled)
	if o.Description != "" {
		row.Description(o.Description)
	}
}

func choiceLabel(p *token.Palette, label string) {
	if label == "" {
		return
	}
	ui.Text(label).Style(token.TextBody.Attr(), s.TextColor(p.Text.Primary), s.SingleLine(true))
}
