package dialog

import (
	"github.com/ZerGo0/editor/internal/design/token"
	s "github.com/egoist/mygo/style"
	"github.com/egoist/mygo/ui"
)

type Options struct {
	Width token.Size
	Hint  string
}

func Modal(open *ui.Signal[bool], title string, o Options, body func()) {
	p := token.Of()
	width := o.Width
	if width.Px() <= 0 {
		width = token.DialogWidth
	}
	ui.DialogBase(open, func(backdrop, panel ui.Element) {
		backdrop.Style(s.Background(p.Shadow.Alpha(token.OpacityScrim.Value())))
		panel.Style(s.Width(width.Px()), s.Padding(token.PadPanel.Px()), s.Radius(token.RadiusDialog.Px()), s.Background(p.Layer.Widget),
			s.BorderWidth(token.BorderWidth.Px()), s.BorderColor(p.Border.Widget), token.ElevationDialog.Attr(p)).Label(title)
		ui.Column().Style(s.Width(s.Fill), s.Gap(token.GapGroup.Px())).Children(func() {
			ui.Text(title).Style(token.TextHeading.Attr(), s.TextColor(p.Text.Primary)).Role(ui.RoleHeading).Level(1)
			if o.Hint != "" {
				ui.Text(o.Hint).Style(token.TextParagraph.Attr(), s.TextColor(p.Text.Secondary))
			}
			body()
		})
	})
}

func Actions(buttons func()) ui.Element {
	return ui.Row().Style(s.Width(s.Fill), s.Justify(s.End), s.Align(s.Center), s.Gap(token.GapControl.Px())).Children(buttons)
}
