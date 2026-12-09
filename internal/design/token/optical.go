package token

import (
	"math"

	"github.com/egoist/mygo/style"
	"github.com/egoist/mygo/ui"
)

var (
	TextRise  = Size{1}
	BadgeRise = Size{0.5}
)

func (t TextStyle) ApplyLine(el ui.Element) ui.Element {
	t.Apply(el)
	if lift := 2 * t.rise.Px(); lift > 0 {
		el.Style(style.FixedLineHeight(t.line-lift), style.Padding(0, 0, lift, 0))
	}
	return el
}

var GlyphDrop = Size{2}

func (t TextStyle) WholeGlyphDropped(s string) ui.Element {
	lower := 2 * GlyphDrop.Px()
	return t.WholeText(s).Style(style.FixedLineHeight(t.line-lower), style.Padding(lower, 0, 0, 0))
}

func (t TextStyle) WholeText(s string) ui.Element {
	return t.ApplyLine(ui.Text(s)).Style(style.MinWidth(t.wholeWidth(s)), style.TextAlign(style.Center))
}

func (t TextStyle) WholeTextMax(s string, limit float32) (el ui.Element, cut bool) {
	w := t.wholeWidth(s)
	return t.ApplyLine(ui.Text(s)).Style(style.MinWidth(min(w, limit)), style.MaxWidth(limit), style.TextAlign(style.Center), style.SingleLine(true)), w > limit
}

func (t TextStyle) Width(s string) float32 {
	return ui.ShapeText(s, t.Attr(), 0).Width
}

func (t TextStyle) wholeWidth(s string) float32 {
	return float32(math.Ceil(float64(t.Width(s))))
}
