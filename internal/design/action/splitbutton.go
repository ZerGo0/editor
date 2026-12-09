package action

import (
	"github.com/ZerGo0/editor/internal/design/token"
	"github.com/ZerGo0/editor/internal/icons"
	s "github.com/egoist/mygo/style"
	"github.com/egoist/mygo/ui"
)

const (
	defaultMenuLabel = "More Actions..."
)

type SplitOptions struct {
	Variant   Variant
	Icon      *ui.SVG
	Keys      string
	Tooltip   string
	Disabled  func() bool
	ID        string
	MenuLabel string
	Menu      func(m *ui.Menu)
	Wide      bool
}

var (
	splitShape = s.Of(s.Height(token.ControlHeight.Px()), s.Radius(token.RadiusControl.Px()), s.Align(s.Stretch), s.NoShrink(true),
		s.BorderWidth(token.BorderWidth.Px()))
	splitActionShape = s.Of(s.Grow(1), s.Padding(0, token.PadButtonX.Px()), s.Gap(token.GapInline.Px()), s.Align(s.Center), s.Justify(s.Center),
		s.Radius(token.RadiusControl.Px(), 0, 0, token.RadiusControl.Px()))
	splitSeparatorShape = s.Of(s.Width(token.BorderWidth.Px()), s.Height(token.IconSize.Px()), s.AlignSelf(s.Center), s.NoShrink(true))
	splitArrowShape     = s.Of(s.Width(token.SplitArrowWidth.Px()), s.Align(s.Center), s.Justify(s.Center), s.NoShrink(true),
		s.Radius(0, token.RadiusControl.Px(), token.RadiusControl.Px(), 0))
)

func SplitButton(label string, o SplitOptions) ui.Element {
	p := token.Of()
	menuLabel := o.MenuLabel
	if menuLabel == "" {
		menuLabel = defaultMenuLabel
	}
	colors := colorsOf(p, o.Variant)
	separator := p.Control.ButtonBorder
	if o.Variant == Primary {
		separator = p.Accent.Text.Alpha(token.OpacitySeparator.Value())
	}
	var wide s.Attr
	if o.Wide {
		wide = s.Width(s.Fill)
	}
	var button ui.Element
	group := ui.Row().Key(keyOf(o.ID, label)).Style(splitShape, s.Background(colors.bg), s.BorderColor(colors.border), s.TextColor(colors.fg), wide).
		Role(ui.RoleGroup).Label(label)
	disable(group, o.Disabled)
	group.Children(func() {
		button = ui.ButtonBase().Key("action").Style(splitActionShape, colors.states()).Label(label).FocusRingOffset(-token.BorderWidth.Px())
		if tip := tooltipText(label, o.Tooltip, o.Keys); tip != label {
			Tooltip(button, tip)
		}
		button.Children(func() { buttonContent(o.Icon, label) })
		ui.Box().Style(splitSeparatorShape, s.Background(separator))
		arrow := ui.ButtonBase().Key("menu").Style(splitArrowShape, colors.states()).Label(menuLabel).FocusRingOffset(-token.BorderWidth.Px())
		Tooltip(arrow, menuLabel)
		arrow.Children(func() { glyph(icons.ChevronDown) })
		if o.Menu != nil {
			PopoverMenu(arrow, o.Menu, ui.PopoverMenuButtonOptions{Placement: menuBelowEnd})
		}
	})
	return button
}
