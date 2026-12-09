package finder

import (
	"github.com/ZerGo0/editor/internal/design/field"
	"github.com/ZerGo0/editor/internal/design/picker"
	"github.com/ZerGo0/editor/internal/findwidget"
	"github.com/egoist/mygo/ui"
)

func (d *Dialog) shortcuts() []picker.Shortcut {
	out := []picker.Shortcut{{Mods: ui.Cmd | ui.Shift, Key: ui.Key1, Run: d.replaceSelected}}
	add := func(when func() bool, toggles ...field.Toggle) {
		for _, t := range toggles {
			on := t.On
			out = append(out, picker.Shortcut{Mods: findwidget.ToggleMods, Key: findwidget.ToggleKey(t.Label), Run: func() {
				if when() {
					on.Set(!on.Peek())
				}
			}})
		}
	}
	add(d.onTextTab, findwidget.Toggles(d.st.matchCase, d.st.wholeWord, d.st.regex)...)
	add(d.replaceVisible, findwidget.PreserveCase(d.st.preserveCase))
	return out
}
