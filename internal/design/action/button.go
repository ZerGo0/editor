package action

import (
	"github.com/ZerGo0/editor/internal/design/token"
	s "github.com/egoist/mygo/style"
	"github.com/egoist/mygo/ui"
)

type Variant uint8

const (
	Secondary Variant = iota
	Primary
	Ghost
)

type ButtonOptions struct {
	Variant  Variant
	Icon     *ui.SVG
	Keys     string
	Tooltip  string
	Disabled func() bool
	Small    bool
	ID       string
}

var (
	buttonShape = s.Of(s.Height(token.ControlHeight.Px()), s.Padding(0, token.PadButtonX.Px()), s.Gap(token.GapInline.Px()),
		s.Radius(token.RadiusControl.Px()), s.Align(s.Center), s.Justify(s.Center), s.NoShrink(true))
	smallButtonShape = s.Of(buttonShape, s.Height(token.ControlHeightSmall.Px()), s.Padding(0, token.PadControlX.Px()))
)

func Button(label string, o ButtonOptions) ui.Element {
	shape := buttonShape
	if o.Small {
		shape = smallButtonShape
	}
	b := ui.ButtonBase().Key(keyOf(o.ID, label)).Style(shape, colorsOf(token.Of(), o.Variant).look()).Label(label).
		FocusRingOffset(token.FocusRingOffsetOuter.Px())
	disable(b, o.Disabled)
	if tip := tooltipText(label, o.Tooltip, o.Keys); tip != label {
		Tooltip(b, tip)
	}
	return b.Children(func() { buttonContent(o.Icon, label) })
}

func buttonContent(icon *ui.SVG, label string) {
	if icon != nil {
		glyph(icon).Style(s.NoShrink(true))
	}
	token.TextBody.WholeText(label).Style(s.SingleLine(true))
}

type buttonColors struct{ bg, hover, pressed, fg, border s.Color }

func colorsOf(p *token.Palette, v Variant) buttonColors {
	switch v {
	case Primary:
		return buttonColors{p.Accent.Base, p.Accent.Hover, p.Accent.Hover, p.Accent.Text, p.Control.ButtonBorder}
	case Ghost:
		return buttonColors{s.Transparent, p.Control.Hover, p.Control.Pressed, p.Text.Primary, s.Transparent}
	}
	return buttonColors{p.Control.Secondary, p.Control.SecondaryHover, p.Control.SecondaryHover, p.Control.SecondaryText, p.Control.ButtonBorder}
}

func (c buttonColors) look() s.Attr {
	return s.Of(s.Background(c.bg), s.BorderWidth(token.BorderWidth.Px()), s.BorderColor(c.border), s.TextColor(c.fg), c.states())
}

func (c buttonColors) states() s.Attr {
	return s.Of(s.Hover(s.Background(c.hover)), s.Pressed(s.Background(c.pressed)))
}

func tooltipText(label, tooltip, keys string) string {
	if tooltip == "" {
		tooltip = label
	}
	return Hint(tooltip, keys)
}
