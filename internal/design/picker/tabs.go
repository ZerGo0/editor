package picker

import (
	"github.com/ZerGo0/editor/internal/design/action"
	"github.com/ZerGo0/editor/internal/design/token"
	s "github.com/egoist/mygo/style"
	"github.com/egoist/mygo/ui"
)

type Tab struct {
	Title   string
	Command string
}

var (
	tabsShape = s.Of(s.Height(token.ControlHeight.Px()), s.Align(s.Stretch), s.Gap(token.GapTight.Px()), s.NoShrink(true))
	tabShape  = s.Of(s.Height(s.Fill), s.Padding(0, token.PadControlX.Px()), s.Radius(token.RadiusControl.Px()), s.Align(s.Center), s.Justify(s.Center), s.NoShrink(true))
)

func Tabs(label string, selected *ui.Signal[int], tabs []Tab) ui.Element {
	p := token.Of()
	look := s.Of(tabShape, s.TextColor(p.Text.Secondary),
		s.Hover(s.Background(p.Control.Hover), s.TextColor(p.Text.Primary)),
		s.Checked(s.Background(p.Control.ToggleActive), s.TextColor(p.Text.Strong)))
	parts := ui.TabsBase(selected)
	parts.List.Style(tabsShape).Label(label).Children(func() {
		for _, t := range tabs {
			tab := parts.Tab().Style(look).Label(t.Title)
			if t.Command != "" {
				info, _ := action.Lookup(t.Command)
				action.Tooltip(tab, action.Hint(info.Title, info.Keys))
			}
			tab.Children(func() {
				token.TextBody.WholeText(t.Title).Style(s.SingleLine(true)).AccessHidden(true)
			})
		}
	})
	return parts.List
}
