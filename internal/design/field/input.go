package field

import (
	"github.com/ZerGo0/editor/internal/design/token"
	"github.com/egoist/mygo/ui"
)

type InputOptions struct {
	Placeholder string
	Error       func() string
	Icon        *ui.SVG
	Toggles     []Toggle
	Actions     []Action
	Disabled    func() bool
	ReadOnly    bool
	AutoFocus   bool
	ID          string
}

func TextInput(label string, value *ui.Signal[string], o InputOptions) *ui.TextInputElement {
	f := frame{label: label, error: o.Error, leading: o.Icon, toggles: o.Toggles, actions: o.Actions, disabled: o.Disabled}
	var in *ui.TextInputElement
	f.build(token.Of(), false, func() ui.Element {
		in = ui.TextInputBase(value).Placeholder(o.Placeholder).ReadOnly(o.ReadOnly)
		in.Key(keyOf(o.ID, label))
		dropSwallowed(in, value)
		if o.AutoFocus {
			in.AutoFocus()
		}
		return in.Element
	})
	return in
}

func keyOf(id, label string) string {
	if id != "" {
		return id
	}
	return label
}
