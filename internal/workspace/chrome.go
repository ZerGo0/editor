package workspace

import (
	"github.com/ZerGo0/editor/internal/design/action"
	"github.com/egoist/mygo/ui"
)

func (w *Workspace) iconButton(c *ui.Context, icon *ui.SVG, label, command string, active bool, fn func()) ui.Element {
	b := action.IconButton(c, icon, label, action.IconOptions{Keys: w.keyLabel(command), Active: active})
	if b.Clicked() {
		fn()
	}
	return b
}

func (w *Workspace) commandItem(m *ui.Menu, label, command string) {
	if action.Item(m, label, w.commandOptions(command)).Chosen() {
		w.run(command)
	}
}

func (w *Workspace) commandOptions(command string) action.ItemOptions {
	o := action.ItemOptions{ID: command}
	chords := w.env.Keys.Current.For(command)
	for _, ch := range chords {
		if len(ch) == 1 && !ch[0].ByCode() {
			o.Mods, o.Key = ch[0].Mods, ch[0].Key
			return o
		}
	}
	if len(chords) > 0 {
		o.Detail = chords[0].Label()
	}
	return o
}
