package testutil

import (
	"github.com/ZerGo0/editor/internal/design/token"
	s "github.com/egoist/mygo/style"
	"github.com/egoist/mygo/ui"
)

func NaturalTextWidth(text string) float32 {
	return ui.ShapeText(text, s.FontSize(token.TextBody.Px()), 0).Width
}
