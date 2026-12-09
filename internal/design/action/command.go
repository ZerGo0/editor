package action

import (
	"sync/atomic"

	"github.com/egoist/mygo/ui"
)

type CommandInfo struct {
	Title    string
	Keys     string
	Disabled bool
}

type Commands interface {
	Lookup(id string) (CommandInfo, bool)
	Run(id string)
}

var commands atomic.Pointer[Commands]

func SetCommands(src Commands) {
	if src == nil {
		commands.Store(nil)
		return
	}
	commands.Store(&src)
}

func Lookup(id string) (CommandInfo, bool) {
	src := commands.Load()
	if src == nil || id == "" {
		return CommandInfo{Title: id, Disabled: true}, false
	}
	info, ok := (*src).Lookup(id)
	if !ok {
		return CommandInfo{Title: id, Disabled: true}, false
	}
	if info.Title == "" {
		info.Title = id
	}
	return info, true
}

func Run(id string) {
	if src := commands.Load(); src != nil {
		(*src).Run(id)
	}
}

func CommandIconButton(icon *ui.SVG, id string) ui.Element {
	info, _ := Lookup(id)
	b := iconButton(icon, info.Title, IconOptions{Disabled: commandDisabled(id), ID: id})
	return commandTooltip(b, id, true)
}

func CommandButton(id string, v Variant) ui.Element {
	info, _ := Lookup(id)
	b := Button(info.Title, ButtonOptions{Variant: v, Disabled: commandDisabled(id), ID: id})
	return commandTooltip(b, id, false)
}

func commandTooltip(b ui.Element, id string, withoutKeys bool) ui.Element {
	return Tooltip(b, func() string {
		info, _ := Lookup(id)
		if info.Keys == "" && !withoutKeys {
			return ""
		}
		return Hint(info.Title, info.Keys)
	}).OnClick(func() { Run(id) })
}

func CommandItem(m *ui.Menu, id string) *ui.MenuItem {
	info, _ := Lookup(id)
	return Item(m, info.Title, ItemOptions{Detail: info.Keys, Disabled: info.Disabled, ID: id}).OnClick(func() { Run(id) })
}

func commandDisabled(id string) func() bool {
	return func() bool {
		info, _ := Lookup(id)
		return info.Disabled
	}
}
