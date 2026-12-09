package finder

import (
	"strings"
	"unicode/utf8"

	"github.com/ZerGo0/editor/internal/design/list"
	"github.com/ZerGo0/editor/internal/design/token"
	"github.com/ZerGo0/editor/internal/search/textsearch"
	"github.com/egoist/mygo/style"
	"github.com/egoist/mygo/ui"
)

const (
	beforeContext = 24
	ellipsis      = "…"
	multilineMark = " …"
	trimSet       = " \t"
)

var (
	boldSpan     = style.FontWeight(style.Weight(token.WeightBold))
	inlineRadius = style.Radius(token.RadiusInline.Px())
)

type matchParts struct {
	before string
	hit    string
	after  string
}

func splitMatch(m textsearch.Match) matchParts {
	line := m.Preview
	start, end := min(m.PreviewStart, len(line)), min(m.PreviewEnd, len(line))
	start = max(start, 0)
	end = max(end, start)
	before := tailRunes(strings.TrimLeft(line[:start], trimSet), beforeContext)
	return matchParts{before: before, hit: line[start:end], after: line[end:]}
}

func tailRunes(s string, n int) string {
	if utf8.RuneCountInString(s) <= n {
		return s
	}
	runes := []rune(s)
	return ellipsis + string(runes[len(runes)-n:])
}

func matchSpans(p *token.Palette, s list.Style, m textsearch.Match, replacement string, replacing bool) []ui.Span {
	parts := splitMatch(m)
	spans := []ui.Span{{Text: parts.before, Style: style.TextColor(s.Text)}}
	hit := ui.Span{Text: parts.hit, Style: style.Of(boldSpan, style.TextColor(s.Highlight))}
	if replacing {
		hit.Style = style.Of(boldSpan, style.TextColor(s.Text), style.Strikethrough(true), style.Background(p.Diff.RemovedText), inlineRadius)
		spans = append(spans, hit)
		if replacement != "" {
			spans = append(spans, ui.Span{Text: replacement, Style: style.Of(boldSpan, style.TextColor(s.Text), style.Background(p.Diff.InsertedText), inlineRadius)})
		}
	} else {
		spans = append(spans, hit)
	}
	spans = append(spans, ui.Span{Text: parts.after, Style: style.TextColor(s.Text)})
	if m.Multiline() {
		spans = append(spans, ui.Span{Text: multilineMark, Style: style.Of(boldSpan, style.TextColor(s.Text))})
	}
	return spans
}
