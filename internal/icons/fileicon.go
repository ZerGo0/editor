package icons

import (
	"github.com/ZerGo0/editor/internal/design/token"
	"github.com/ZerGo0/editor/internal/fileicons"
	s "github.com/egoist/mygo/style"
	"github.com/egoist/mygo/ui"
)

func FileLeading(name string, dir, open bool) func() {
	return func() { FileIcon(name, dir, open, token.IconSize.Px()) }
}

func FileIcon(name string, dir, open bool, size float32) ui.Element {
	if token.Of().IsSkeleton() {
		return Placeholder(size)
	}
	icon := fileicons.For(name)
	if dir {
		icon = fileicons.Folder(name, open)
	}
	return icon.ViewSize(float64(size)).Style(s.NoShrink(true)).AccessHidden(true)
}
