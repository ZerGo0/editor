package list

import (
	"github.com/ZerGo0/editor/internal/design/token"
	s "github.com/egoist/mygo/style"
	"github.com/egoist/mygo/ui"
)

func Spans(label string, matches []int, color, highlight s.Color) []ui.Span {
	if len(matches) == 0 {
		return []ui.Span{{Text: label, Style: s.TextColor(color)}}
	}
	marked := make(map[int]bool, len(matches))
	for _, m := range matches {
		marked[m] = true
	}
	var spans []ui.Span
	runes := []rune(label)
	start := 0
	for i := 1; i <= len(runes); i++ {
		if i < len(runes) && marked[i] == marked[start] {
			continue
		}
		span := ui.Span{Text: string(runes[start:i]), Style: s.TextColor(color)}
		if marked[start] {
			span.Style = s.Of(s.TextColor(highlight), s.FontWeight(s.Weight(token.WeightBold)))
		}
		spans = append(spans, span)
		start = i
	}
	return spans
}
