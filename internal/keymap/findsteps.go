package keymap

import (
	"github.com/egoist/mygo/ui"
	"github.com/egoist/mygo/ui/editor"
)

func (k *Keymap) FindSteps() []editor.Binding {
	if !k.stepsReady {
		k.steps, k.stepsReady = k.findSteps(), true
	}
	return k.steps
}

func (k *Keymap) findSteps() []editor.Binding {
	var out []editor.Binding
	for _, cmd := range []editor.Command{editor.FindNext, editor.FindPrevious} {
		for _, c := range k.For(EditorCommandID(cmd)) {
			if len(c) == 1 && !c[0].ByCode() && c[0].Key != ui.KeyEnter {
				out = append(out, editor.Binding{Mods: c[0].Mods, Key: c[0].Key, Command: cmd})
			}
		}
	}
	return out
}
