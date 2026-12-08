package findwidget

import (
	"github.com/egoist/mygo/ui"
	"github.com/egoist/mygo/ui/editor"
)

var defaultSteps = stepsOf(editor.DefaultBindings())

func stepsOf(bindings []editor.Binding) []editor.Binding {
	var out []editor.Binding
	for _, b := range bindings {
		if b.ThenKey == 0 && (b.Command == editor.FindNext || b.Command == editor.FindPrevious) {
			out = append(out, b)
		}
	}
	return out
}

func (sh *Shared) Step(mods ui.Modifiers, key ui.Key) (backward, ok bool) {
	steps := defaultSteps
	if sh != nil && sh.Steps != nil {
		steps = sh.Steps()
	}
	for _, b := range steps {
		if b.Mods == mods && b.Key == key {
			return b.Command == editor.FindPrevious, true
		}
	}
	return false, false
}

func stepShortcuts(el ui.Element, f *editor.FindBar, sh *Shared) {
	el.OnKey(func(k ui.KeyEvent) bool {
		backward, ok := sh.Step(k.Mods, k.Key)
		if !ok {
			return false
		}
		sh.remember(f.Query().Peek())
		if backward {
			f.Previous()
		} else {
			f.Next()
		}
		return true
	})
}
