package field

import (
	"unicode/utf8"

	"github.com/ZerGo0/editor/internal/design/action"
	"github.com/ZerGo0/editor/internal/design/token"
	"github.com/ZerGo0/editor/internal/icons"
	"github.com/egoist/mygo/ui"
)

const clearLabel = "Clear"

type SearchOptions struct {
	Placeholder string
	Error       func() string
	Toggles     []Toggle
	Disabled    func() bool
	AutoFocus   bool
	NoIcon      bool
	ID          string
}

func SearchInput(label string, query *ui.Signal[string], o SearchOptions) *ui.TextInputElement {
	f := frame{label: label, error: o.Error, toggles: o.Toggles, disabled: o.Disabled}
	if !o.NoIcon {
		f.leading = icons.Search
	}
	f.trailing = func() {
		ui.Show(func() bool { return query.Get() != "" }, func() {
			action.IconButton(icons.Close, clearLabel+" "+label, action.IconOptions{Tooltip: clearLabel, Keys: "Esc"}).OnClick(func() { query.Set("") })
		})
	}
	var in *ui.TextInputElement
	f.build(token.Of(), false, func() ui.Element {
		in = ui.TextInputBase(query).Placeholder(o.Placeholder).Search()
		in.Key(keyOf(o.ID, label))
		dropSwallowed(in, query)
		if o.AutoFocus {
			in.AutoFocus()
		}
		in.OnKey(func(k ui.KeyEvent) bool {
			text := query.Peek()
			if k.Key != ui.KeyEscape || k.Mods != 0 || text == "" {
				return false
			}
			in.ReplaceText(0, utf8.RuneCountInString(text), "")
			return true
		})
		return in.Element
	})
	return in
}
