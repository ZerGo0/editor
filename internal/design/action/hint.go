package action

import "github.com/egoist/mygo/ui"

func Hint(label, keys string) string {
	if keys == "" {
		return label
	}
	return label + " (" + keys + ")"
}

func keyOf(id, label string) string {
	if id != "" {
		return id
	}
	return label
}

func disable(el ui.Element, disabled func() bool) {
	if disabled != nil {
		el.Disabled(disabled)
	}
}
