package pane

import (
	"strings"

	"github.com/ZerGo0/editor/internal/design/feedback"
	"github.com/ZerGo0/editor/internal/design/token"
	s "github.com/egoist/mygo/style"
	"github.com/egoist/mygo/ui"
)

type TitleOptions struct {
	Actions     func()
	ShowActions bool
	Busy        bool
}

var (
	viewTitleRow  = s.Of(s.Height(token.ViewTitleHeight.Px()), s.Width(s.Fill), s.NoShrink(true), s.Align(s.Center), s.Padding(0, token.PadRow.Px(), 0, token.PadView.Px()), s.Gap(token.GapInline.Px()))
	viewTitleText = s.Of(token.TextCaption.Attr(), s.SingleLine(true), s.Grow(1), s.MinWidth(0))
)

func ViewTitle(title string, o TitleOptions) ui.Element {
	p := token.Of()
	row := ui.Row().Key("view-title:" + title).Style(viewTitleRow).Group()
	row.Children(func() {
		ui.Text(strings.ToUpper(title)).Style(viewTitleText, s.TextColor(p.Text.Primary)).Role(ui.RoleHeading).Level(1).Label(title)
		sectionActions(title, o.Actions, o.ShowActions)
		if o.Busy {
			feedback.ProgressBar(title).Style(busyBar)
		}
	})
	return row
}
