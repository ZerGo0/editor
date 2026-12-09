package action

import (
	"github.com/ZerGo0/editor/internal/design/token"
	s "github.com/egoist/mygo/style"
	"github.com/egoist/mygo/ui"
)

type IconOptions struct {
	Keys      string
	Tooltip   string
	Active    func() bool
	Disabled  func() bool
	KeepFocus bool
	Tone      token.Tone
	ID        string
}

var (
	iconButtonShape = s.Of(s.Width(token.IconButtonSize.Px()), s.Height(token.IconButtonSize.Px()), s.Radius(token.RadiusControl.Px()),
		s.Align(s.Center), s.Justify(s.Center), s.NoShrink(true))
	toggleShape = s.Of(s.Width(token.ToggleSize.Px()), s.Height(token.ToggleSize.Px()), s.Radius(token.RadiusInline.Px()),
		s.Align(s.Center), s.Justify(s.Center), s.NoShrink(true))
	glyphShape = s.Of(s.Width(token.IconSize.Px()), s.Height(token.IconSize.Px()))
)

func IconButton(icon *ui.SVG, label string, o IconOptions) ui.Element {
	return Tooltip(iconButton(icon, label, o), tooltipText(label, o.Tooltip, o.Keys))
}

func iconButton(icon *ui.SVG, label string, o IconOptions) ui.Element {
	p := token.Of()
	color := p.Icon
	if o.Tone != token.ToneNeutral {
		color = p.Tone(o.Tone)
	}
	b := ui.ButtonBase().Key(keyOf(o.ID, label)).Style(iconButtonShape, s.TextColor(color), when(o.Active, s.Background(p.Control.Toggled)), fill(p)).Label(label)
	disable(b, o.Disabled)
	keepFocus(b, o)
	return b.Children(func() { glyph(icon) })
}

func MenuIconButton(icon *ui.SVG, label string, o IconOptions, menu func(m *ui.Menu)) ui.Element {
	return PopoverMenu(IconButton(icon, label, o), menu, ui.PopoverMenuButtonOptions{Placement: menuBelowEnd})
}

func ToggleIconButton(icon *ui.SVG, label string, on *ui.Signal[bool], o IconOptions) ui.Element {
	p := token.Of()
	b := ui.ToggleBase(on).Key(keyOf(o.ID, label)).Style(toggleShape, s.TextColor(p.Icon), s.BorderWidth(token.BorderWidth.Px()), s.BorderColor(s.Transparent), fill(p),
		s.Checked(s.Background(p.Control.ToggleActive), s.BorderColor(p.Control.ToggleActiveBorder), s.TextColor(p.Text.Strong))).Label(label)
	disable(b, o.Disabled)
	Tooltip(b, tooltipText(label, o.Tooltip, o.Keys))
	keepFocus(b, o)
	return b.Children(func() { glyph(icon) })
}

func glyph(icon *ui.SVG) ui.Element {
	return ui.Icon(icon).Style(glyphShape)
}

func fill(p *token.Palette) s.Attr {
	return s.Of(s.Hover(s.Background(p.Control.Hover)), s.Pressed(s.Background(p.Control.Pressed)))
}

func when(on func() bool, attrs ...s.Attr) s.Attr {
	if on == nil {
		return s.Attr{}
	}
	return s.When(on, attrs...)
}

func keepFocus(b ui.Element, o IconOptions) {
	if o.KeepFocus {
		b.KeepFocus()
	}
}
