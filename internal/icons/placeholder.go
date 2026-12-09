package icons

import (
	"github.com/ZerGo0/editor/internal/design/token"
	s "github.com/egoist/mygo/style"
	"github.com/egoist/mygo/ui"
)

func Placeholder(size float32) ui.Element {
	return ui.Box().Style(s.Width(size), s.Height(size), s.NoShrink(true), s.Radius(token.RadiusInline.Px()), s.Background(token.Of().Icon)).AccessHidden(true)
}
