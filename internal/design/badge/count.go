package badge

import (
	"strconv"

	"github.com/ZerGo0/editor/internal/design/token"
	s "github.com/egoist/mygo/style"
	"github.com/egoist/mygo/ui"
)

const (
	maxCount     = 999
	overflowMark = "+"
)

var countShape = s.Of(s.Radius(token.RadiusPill.Px()), s.Align(s.Center), s.Justify(s.Center), s.NoShrink(true))

type CountOptions struct {
	Accent bool
	Small  bool
	Label  string
}

func CountText(n int) string {
	if n > maxCount {
		return strconv.Itoa(maxCount) + overflowMark
	}
	return strconv.Itoa(n)
}

func Count(n int, o CountOptions) ui.Element {
	p := token.Of()
	bg, fg := p.Badge.Background, p.Badge.Text
	if o.Accent {
		bg, fg = p.Badge.Accent, p.Badge.AccentText
	}
	height, padX, style := token.BadgeHeight.Px(), token.PadBadgeX.Px(), token.TextBadge
	if o.Small {
		height, padX, style = token.BadgeSmall.Px(), token.PadBadgeSmallX.Px(), token.TextBadgeSmall
	}
	el := ui.Row().Style(countShape, s.Background(bg), s.MinWidth(height), s.Height(height), s.Padding(0, padX))
	el.Children(func() {
		text := style.WholeText(CountText(n)).Style(s.TextColor(fg), s.SingleLine(true))
		if o.Label != "" {
			text.AccessHidden(true)
		}
	})
	if o.Label != "" {
		el.Label(o.Label)
	}
	return el
}

func CountIfAny(n func() int) {
	ui.DynamicOn(n, func(n int) {
		if n > 0 {
			Count(n, CountOptions{})
		}
	})
}

func Decoration(status token.GitStatus) ui.Element {
	p := token.Of()
	return token.TextLabel.Apply(ui.Text(status.Letter())).Style(s.FontWeight(s.Weight(token.WeightSemibold)), s.TextColor(p.GitColor(status)),
		s.Width(token.DecorationWidth.Px()), s.TextAlign(s.Center), s.SingleLine(true), s.NoShrink(true))
}
