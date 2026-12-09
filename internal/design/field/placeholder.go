package field

import (
	"sort"

	"github.com/ZerGo0/editor/internal/design/token"
)

const placeholderEllipsis = "…"

func oneLinePlaceholder(text string, room float32) string {
	if text == "" || room <= 0 || token.TextBody.Width(text) <= room {
		return text
	}
	runes := []rune(text)
	fit := sort.Search(len(runes), func(n int) bool {
		return token.TextBody.Width(string(runes[:n+1])+placeholderEllipsis) > room
	})
	return string(runes[:fit]) + placeholderEllipsis
}
