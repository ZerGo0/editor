package chrome

import (
	"strconv"

	"github.com/ZerGo0/editor/internal/design/action"
	"github.com/ZerGo0/editor/internal/design/token"
	"github.com/ZerGo0/editor/internal/icons"
	s "github.com/egoist/mygo/style"
	"github.com/egoist/mygo/ui"
)

var (
	crumbsShape = s.Of(s.Height(token.RowHeight.Px()), s.Width(s.Fill), s.MinWidth(0), s.Overflow(s.Clip), s.Padding(0, token.PadRow.Px()), s.Align(s.Center),
		s.Gap(token.GapTight.Px()))
	crumbShape = s.Of(s.Height(token.RowHeight.Px()), s.Padding(0, token.PadInputEnd.Px()), s.Gap(token.GapInline.Px()), s.Align(s.Center),
		s.Radius(token.RadiusControl.Px()), s.MinWidth(0), s.Shrink(1))
	crumbTextShape = s.Of(token.TextBody.Attr(), s.SingleLine(true), s.MinWidth(0), s.Shrink(1))
)

type Crumb struct {
	Label   string
	Icon    *ui.SVG
	Leading func()
	Menu    func(m *ui.Menu)
	Focus   *ui.Signal[bool]
	Open    *ui.Signal[bool]
}

func Breadcrumbs(label string, crumbs []Crumb) ui.Element {
	p := token.Of()
	return ui.Row().Key("breadcrumbs:" + label).Style(crumbsShape).Role(ui.RoleNavigation).Label(label).FocusGroup(ui.Horizontal).
		Children(func() {
			for i, cr := range crumbs {
				if i > 0 {
					ui.Icon(icons.ChevronRight).Style(smallIconShape, s.TextColor(p.Text.Secondary)).AccessHidden(true)
				}
				crumb(p, i, cr, i == len(crumbs)-1)
			}
		})
}

func crumb(p *token.Palette, i int, cr Crumb, last bool) {
	color := p.Text.Secondary
	if last {
		color = p.Text.Primary
	}
	b := ui.ButtonBase().Key("crumb:"+strconv.Itoa(i)).Style(crumbShape, s.TextColor(color), s.Hover(s.TextColor(p.Text.Primary)),
		s.Pressed(s.Background(p.Control.Pressed))).Label(cr.Label)
	b.Children(func() {
		if cr.Leading != nil {
			cr.Leading()
		} else if cr.Icon != nil {
			ui.Icon(cr.Icon).Style(iconShape, s.TextColor(p.Icon)).AccessHidden(true)
		}
		ui.Text(cr.Label).Style(crumbTextShape).AccessHidden(true)
	})
	if cr.Focus != nil {
		ui.Watch(cr.Focus.Get, func(on, _ bool) {
			if on {
				cr.Focus.Set(false)
				b.AutoFocus()
			}
		})
	}
	if cr.Menu != nil {
		action.PopoverMenu(b, cr.Menu, ui.PopoverMenuButtonOptions{Open: cr.Open})
	}
}
