package findwidget

import (
	"github.com/ZerGo0/editor/internal/design/action"
	"github.com/ZerGo0/editor/internal/icons"
	"github.com/egoist/mygo/ui"
)

type Button struct {
	Icon  *ui.SVG
	Label string
	Keys  string
}

var (
	PreviousMatch   = Button{Icon: icons.ArrowUp, Label: "Previous Match", Keys: "⇧↩"}
	NextMatch       = Button{Icon: icons.ArrowDown, Label: "Next Match", Keys: "↩"}
	FindInSelection = Button{Icon: icons.Selection, Label: "Find in Selection", Keys: "⌥⌘L"}
	Close           = Button{Icon: icons.Close, Label: "Close", Keys: "Esc"}
	ReplaceOne      = Button{Icon: icons.Replace, Label: "Replace", Keys: "↩"}
	ReplaceAll      = Button{Icon: icons.ReplaceAll, Label: "Replace All", Keys: "⌘↩"}
)

func (b Button) Render(disabled func() bool) ui.Element {
	return action.IconButton(b.Icon, b.Label, action.IconOptions{Keys: b.Keys, Disabled: disabled, KeepFocus: true})
}

func (b Button) Toggle(on *ui.Signal[bool]) ui.Element {
	return action.ToggleIconButton(b.Icon, b.Label, on, action.IconOptions{Keys: b.Keys, KeepFocus: true})
}
