package badge

import (
	"github.com/ZerGo0/editor/internal/design/action"
	"github.com/ZerGo0/editor/internal/design/token"
	s "github.com/egoist/mygo/style"
	"github.com/egoist/mygo/ui"
)

type CodeMarkOptions struct {
	Font    ui.Font
	Tone    token.Tone
	Tooltip string
}

func CodeMarkWidth(text string, font ui.Font) float32 {
	return ui.ShapeText(text, s.Of(s.Font(font.Family), s.FontSize(font.Size)), 0).Width
}

func CodeMark(e ui.Element, text string, o CodeMarkOptions) ui.Element {
	p := token.Of()
	fg, border := p.Text.Primary, p.Severity.Warning
	if o.Tone == token.ToneError {
		fg, border = p.Severity.Error, p.Severity.ErrorBorder
		e.Style(s.Background(p.Severity.ErrorBackground))
	}
	e.Style(s.Align(s.Center), s.Justify(s.Center), s.Radius(token.RadiusInline.Px()), s.BorderWidth(token.BorderWidth.Px()), s.BorderColor(border))
	action.Tooltip(e, o.Tooltip)
	if text != "" {
		e.Children(func() {
			ui.Text(text).Style(s.Font(o.Font.Family), s.FontSize(o.Font.Size), s.TextColor(fg), s.SingleLine(true)).AccessHidden(true)
		})
	}
	return e
}
