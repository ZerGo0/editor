package app

import (
	"fmt"
	"log"
	"os"
	"path/filepath"

	"github.com/ZerGo0/editor/internal/applog"
	"github.com/ZerGo0/editor/internal/desktop"
	"github.com/ZerGo0/editor/internal/shellcmd"
	"github.com/egoist/mygo"
)

func executable() (string, error) {
	exe, err := os.Executable()
	if err != nil {
		return "", err
	}
	return filepath.EvalSymlinks(exe)
}

func refreshCommand() {
	exe, err := executable()
	if err == nil {
		err = shellcmd.Refresh(exe)
	}
	if err != nil {
		log.Printf("refresh the '%s' command: %v", shellcmd.Name, err)
	}
}

func (a *App) installCommand(*mygo.MenuItem, *mygo.Window) {
	exe, err := executable()
	path := ""
	if err == nil {
		path, err = shellcmd.Install(exe)
	}
	a.refreshMenu()
	applog.Go(func() {
		if err != nil {
			desktop.Error("Cannot install the '"+shellcmd.Name+"' command", err.Error())
			return
		}
		_, _ = desktop.Message(mygo.MessageOptions{
			Type:    mygo.MessageInfo,
			Message: "The '" + shellcmd.Name + "' command is installed.",
			Detail:  fmt.Sprintf("It is at %s. Make sure that %s is in your PATH. Run '%s .' to open the current folder.", path, filepath.Dir(path), shellcmd.Name),
		})
	})
}

func (a *App) uninstallCommand(*mygo.MenuItem, *mygo.Window) {
	_, err := shellcmd.Uninstall()
	a.refreshMenu()
	if err != nil {
		go desktop.Error("Cannot uninstall the '"+shellcmd.Name+"' command", err.Error())
	}
}
