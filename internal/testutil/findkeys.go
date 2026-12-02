package testutil

import (
	"github.com/egoist/mygo/ui"
	"github.com/egoist/mygo/ui/editor"
)

func F3FindSteps() []editor.Binding {
	return []editor.Binding{{Key: ui.KeyF3, Command: editor.FindNext}, {Mods: ui.Shift, Key: ui.KeyF3, Command: editor.FindPrevious}}
}
