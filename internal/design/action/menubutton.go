package action

import "github.com/egoist/mygo/ui"

func MenuButton(label string, o ButtonOptions, menu func(m *ui.Menu)) ui.Element {
	return PopoverMenu(Button(label, o), menu, ui.PopoverMenuButtonOptions{Placement: menuBelowEnd})
}
