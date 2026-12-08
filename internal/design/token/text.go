package token

import (
	"strings"

	s "github.com/egoist/mygo/style"
	"github.com/egoist/mygo/ui"
)

const (
	FontMono     = "Menlo"
	FontSkeleton = "Editor Skeleton"
)

const (
	WeightRegular  = 400
	WeightMedium   = 500
	WeightSemibold = 600
	WeightBold     = 700
)

type TextStyle struct {
	size   float32
	weight int
	line   float32
	mono   bool
	upper  bool
	muted  bool
	rise   Size
}

var (
	TextBody       = TextStyle{size: 13, weight: WeightRegular, line: 16}
	TextStrong     = TextStyle{size: 13, weight: WeightSemibold, line: 16}
	TextLabel      = TextStyle{size: 12, weight: WeightRegular, line: 16, rise: TextRise}
	TextParagraph  = TextStyle{size: 12, weight: WeightRegular, line: 18, muted: true}
	TextCaption    = TextStyle{size: 11, weight: WeightRegular, line: 14, muted: true}
	TextTitle      = TextStyle{size: 11, weight: WeightBold, line: 14, upper: true}
	TextHeading    = TextStyle{size: 15, weight: WeightSemibold, line: 20}
	TextBadge      = TextStyle{size: 11, weight: WeightSemibold, line: 14, rise: BadgeRise}
	TextBadgeSmall = TextStyle{size: 9, weight: WeightSemibold, line: 12, rise: BadgeRise}
	TextMono       = TextStyle{size: 12, weight: WeightRegular, line: 16, mono: true}
)

var CodeFontSize = Size{13}

func (t TextStyle) Px() float32 { return t.size }

func (t TextStyle) Weight() int { return t.weight }

func (t TextStyle) LineHeight() float32 { return t.line }

func (t TextStyle) Muted() bool { return t.muted }

func (t TextStyle) Format(s string) string {
	if t.upper {
		return strings.ToUpper(s)
	}
	return s
}

func (t TextStyle) Attr() s.Attr {
	if t.mono {
		return s.Of(s.FontSize(t.size), s.FontWeight(s.Weight(t.weight)), s.FixedLineHeight(t.line), s.Font(FontMono))
	}
	return s.Of(s.FontSize(t.size), s.FontWeight(s.Weight(t.weight)), s.FixedLineHeight(t.line))
}

func (t TextStyle) Apply(el ui.Element) ui.Element {
	return el.Style(t.Attr())
}
