package gitui

import (
	"math"

	"github.com/ZerGo0/editor/internal/design/badge"
	"github.com/ZerGo0/editor/internal/design/token"
	s "github.com/egoist/mygo/style"
	"github.com/egoist/mygo/ui"
)

const (
	refNameMax      = 24
	refNameEllipsis = "…"
	tagSides        = 2
)

func refLabel(name string) string {
	runes := []rune(name)
	if len(runes) <= refNameMax {
		return name
	}
	return string(runes[:refNameMax-1]) + refNameEllipsis
}

func wholeTag(text string, o badge.TagOptions) ui.Element {
	textW := ui.ShapeText(text, token.TextCaption.Attr(), 0).Width
	width := textW + tagSides*(token.PadChipX.Px()+token.BorderWidth.Px())
	if o.Icon != nil {
		width += token.IconSizeGlyph.Px() + token.GapInline.Px()
	}
	whole := float32(math.Ceil(float64(width)))
	return badge.Tag(text, o).Style(s.Width(whole))
}
