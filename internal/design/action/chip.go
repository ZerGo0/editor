package action

import (
	"github.com/ZerGo0/editor/internal/design/token"
	s "github.com/egoist/mygo/style"
	"github.com/egoist/mygo/ui"
)

type ChipOptions struct {
	Active  func() bool
	Count   string
	Tooltip string
	Keys    string
	ID      string
}

var chipShape = s.Of(s.Height(token.TagHeight.Px()), s.Padding(0, token.PadBadgeX.Px()), s.Gap(token.GapInline.Px()), s.Align(s.Center),
	s.NoShrink(true), s.Radius(token.RadiusPill.Px()), s.BorderWidth(token.BorderWidth.Px()))

func Chip(label string, o ChipOptions) ui.Element {
	p := token.Of()
	idle := s.Of(s.Background(p.Control.Hover), s.TextColor(p.Text.Primary))
	pressed := s.Of(s.Background(p.Control.Pressed), s.TextColor(p.Text.Primary))
	active := s.Of(s.Background(p.Control.ToggleActive), s.BorderColor(p.Control.ToggleActiveBorder), s.TextColor(p.Text.Strong))
	b := ui.ButtonBase().Key(keyOf(o.ID, label)).Style(chipShape, s.BorderColor(s.Transparent), s.TextColor(p.Text.Secondary),
		s.Hover(idle), s.Pressed(pressed), when(o.Active, active, s.Hover(active), s.Pressed(active))).
		Role(ui.RoleTab).Label(label).FocusRingOffset(token.FocusRingOffset.Px())
	if o.Active != nil {
		b.AccessSelected(o.Active)
	}
	if tip := tooltipText(label, o.Tooltip, o.Keys); tip != label {
		Tooltip(b, tip)
	}
	return b.Children(func() {
		token.TextLabel.WholeText(label).Style(s.SingleLine(true)).AccessHidden(true)
		if o.Count != "" {
			token.TextCaption.WholeText(o.Count).Style(s.TextColor(p.Text.Secondary), s.SingleLine(true)).AccessHidden(true)
		}
	})
}
