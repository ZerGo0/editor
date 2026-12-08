package field

import (
	"sort"

	"github.com/ZerGo0/editor/internal/design/token"
	"github.com/egoist/mygo/ui"
)

const placeholderEllipsis = "…"

func oneLinePlaceholder(text string, room float32) string {
	if text == "" || room <= 0 || textWidth(text) <= room {
		return text
	}
	runes := []rune(text)
	fit := sort.Search(len(runes), func(n int) bool {
		return textWidth(string(runes[:n+1])+placeholderEllipsis) > room
	})
	return string(runes[:fit]) + placeholderEllipsis
}

func textWidth(s string) float32 {
	return ui.ShapeText(s, token.TextBody.Attr(), 0).Width
}
