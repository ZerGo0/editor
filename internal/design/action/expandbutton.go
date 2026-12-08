package action

import (
	"github.com/ZerGo0/editor/internal/design/token"
	"github.com/ZerGo0/editor/internal/icons"
	s "github.com/egoist/mygo/style"
	"github.com/egoist/mygo/ui"
)

var expandShape = s.Of(s.Width(token.HitTargetMin.Px()), s.AlignSelf(s.Stretch), s.Radius(token.RadiusControl.Px()),
	s.Align(s.Center), s.Justify(s.Center), s.NoShrink(true))

func ExpandButton(label string, expanded func() bool, o IconOptions) ui.Element {
	p := token.Of()
	b := ui.ButtonBase().Key(keyOf(o.ID, label)).Style(expandShape, s.TextColor(p.Icon), fill(p)).Role(ui.RoleDisclosure).Label(label).
		Tooltip(tooltipText(label, o.Tooltip, o.Keys)).Expanded(expanded)
	disable(b, o.Disabled)
	keepFocus(b, o)
	return b.Children(func() {
		ui.Icon(func() *ui.SVG {
			if expanded() {
				return icons.ChevronDown
			}
			return icons.ChevronRight
		}).Style(glyphShape)
	})
}
