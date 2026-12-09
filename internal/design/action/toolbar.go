package action

import (
	"github.com/ZerGo0/editor/internal/design/token"
	s "github.com/egoist/mygo/style"
	"github.com/egoist/mygo/ui"
)

func Toolbar(name string) ui.Element {
	return ui.Row().Style(s.Gap(token.GapTight.Px()), s.Align(s.Center), s.NoShrink(true)).Role(ui.RoleToolbar).Label(name + " Actions")
}
