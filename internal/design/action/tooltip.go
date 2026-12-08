package action

import (
	"github.com/ZerGo0/editor/internal/design/token"
	s "github.com/egoist/mygo/style"
	"github.com/egoist/mygo/ui"
)

var tooltipBelowY = token.TitleBarHeight.Px() + token.TooltipHeight.Px() + token.OffsetTooltip.Px()

func Tooltip[V string | func() string](anchor ui.Element, text V) ui.Element {
	if t, ok := any(text).(string); ok && t == "" {
		return anchor
	}
	p := token.Of()
	look := s.Of(s.MaxWidth(token.TooltipMaxWidth.Px()),
		s.Padding(token.PadTooltipY.Px()-token.TextRise.Px(), token.PadTooltipX.Px(), token.PadTooltipY.Px()+token.TextRise.Px(), token.PadTooltipX.Px()),
		s.Radius(token.RadiusControl.Px()), s.Background(p.Layer.Widget), s.TextColor(p.Text.Primary), token.ElevationPopover.Attr(p))
	ui.TooltipBase(anchor, text, func(tip ui.Element) {
		if a := anchor.Bounds(); a.Y < tooltipBelowY {
			// TECHDEBT: MyGo places tips above their anchor and flips them only where the window has no room, so a clear tip as tall as the room above makes it open below the title bar; use a tip placement once MyGo has one.
			tip.Style(s.Align(s.Start), s.MinHeight(a.Y))
		}
		tip.Role(ui.RoleNone)
		ui.Column().Style(look).Role(ui.RoleTooltip).Label(text).Children(func() { ui.Text(text).Style(token.TextLabel.Attr()) })
	})
	return anchor
}
