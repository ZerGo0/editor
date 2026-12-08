package detail

import (
	"github.com/ZerGo0/editor/internal/design/token"
	"github.com/egoist/mygo/ui/markdown"
)

func MarkdownTheme() *markdown.Theme {
	size := token.TextBody.Px()
	th := &markdown.Theme{
		FontSize:     size,
		LineHeight:   token.Space20.Px() / size,
		BlockSpacing: token.GapStack.Px() / size,
		ItemSpacing:  token.GapInline.Px() / size,
	}
	for i := range th.Headings {
		th.Headings[i].Top = token.GapSection.Px() / size
		th.Headings[i].Bottom = token.GapStack.Px() / size
	}
	return th
}
