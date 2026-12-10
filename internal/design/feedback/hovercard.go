package feedback

import (
	"github.com/ZerGo0/editor/internal/design/token"
	s "github.com/egoist/mygo/style"
	"github.com/egoist/mygo/ui"
)

var (
	hoverCardPlace = ui.Placement{Side: ui.SideRight, Align: s.Start, Offset: token.OffsetPopover.Px()}
	hoverCardShape = s.Of(s.Width(token.PopoverMaxWidth.Px()), s.Padding(token.PadPanel.Px()), s.Radius(token.RadiusPopover.Px()),
		s.BorderWidth(token.BorderWidth.Px()))
	hoverCardBody = s.Of(s.Width(s.Fill), s.Gap(token.GapStack.Px()))
)

func HoverCard[V ui.StringValue](anchor ui.Element, text V, body func()) {
	p := token.Of()
	look := s.Of(hoverCardShape, s.Background(p.Layer.Widget), s.BorderColor(p.Border.Widget), s.TextColor(p.Text.Primary), token.ElevationPopover.Attr(p))
	c := ui.Current()
	open := ui.NewSignal(false)
	var cancel func()
	stop := func() {
		if cancel != nil {
			cancel()
			cancel = nil
		}
	}
	anchor.Description(text).OnHover(func(in bool) {
		stop()
		if in {
			cancel = c.After(token.TooltipDelay, func() { open.Set(true) })
			return
		}
		open.Set(false)
	})
	ui.OnCleanup(stop)
	ui.Show(open, func() {
		ui.AttachTo(anchor, hoverCardPlace, func(panel ui.Element) {
			panel.Style(look).Role(ui.RoleTooltip).IgnoreInput(true)
			ui.Column().Style(hoverCardBody).Children(body)
		})
	})
}
