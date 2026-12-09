package app

import (
	"github.com/ZerGo0/editor/internal/design/action"
	"github.com/ZerGo0/editor/internal/workspace"
	"github.com/egoist/mygo"
	"github.com/egoist/mygo/ui"
)

type commandSource struct {
	app *App
}

func (s commandSource) Lookup(id string) (action.CommandInfo, bool) {
	a := s.app
	cmd := a.commands.Get(id)
	if cmd == nil {
		return action.CommandInfo{}, false
	}
	info := action.CommandInfo{Title: cmd.Title, Keys: a.keys.Current.Label(id)}
	if ws := a.viewWorkspace(); ws != nil {
		info.Disabled = !ws.CommandEnabled(id)
	}
	return info, true
}

func (s commandSource) Run(id string) {
	a := s.app
	var win *mygo.Window
	if ws := a.viewWorkspace(); ws != nil {
		win = ws.Window()
	}
	a.commands.Run(id, win)
}

func (a *App) viewWorkspace() *workspace.Workspace {
	defer func() { _ = recover() }()
	return a.views[ui.Current()]
}

func (a *App) projectView(ws *workspace.Workspace) func() {
	return func() {
		c := ui.Current()
		a.presentMenus(c)
		a.views[c] = ws
		ui.OnCleanup(func() { delete(a.views, c) })
		ws.View()
	}
}
