package list

import (
	"github.com/ZerGo0/editor/internal/design/badge"
	"github.com/ZerGo0/editor/internal/design/token"
	s "github.com/egoist/mygo/style"
	"github.com/egoist/mygo/ui"
)

var toneCountShape = s.Of(token.TextLabel.Attr(), s.FontWeight(s.Weight(token.WeightSemibold)), s.MinWidth(token.DecorationWidth.Px()),
	s.TextAlign(s.Center), s.SingleLine(true), s.NoShrink(true))

func toneCount(p *token.Palette, it Item, active func() bool) {
	color := p.Tone(it.Tone)
	ui.Text(badge.CountText(it.Count)).Style(toneCountShape, s.TextColor(func() s.Color {
		if active() {
			return p.List.ActiveSelectionText
		}
		return color
	}))
}
