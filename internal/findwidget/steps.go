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

func (sh *Shared) Step(pressed func(ui.Modifiers, ui.Key) bool) (backward, ok bool) {
	steps := defaultSteps
	if sh != nil && sh.Steps != nil {
		steps = sh.Steps()
	}
	for _, b := range steps {
		if pressed(b.Mods, b.Key) {
			return b.Command == editor.FindPrevious, true
		}
	}
	return false, false
}

func stepShortcuts(bar ui.Element, f *editor.FindBar, sh *Shared) {
	backward, ok := sh.Step(bar.Shortcut)
	if !ok {
		return
	}
	sh.remember(*f.Query())
	if backward {
		f.Previous()
	} else {
		f.Next()
	}
}
