package prui

import (
	"github.com/ZerGo0/editor/internal/desktop"
	"github.com/ZerGo0/editor/internal/ghshared"
	"github.com/ZerGo0/editor/internal/git"
	"github.com/ZerGo0/editor/internal/github"
	"github.com/egoist/mygo"
)

const (
	confirmButton = 0
	cancelButton  = 1
)

func defaultEnv() Env {
	newBackend := func(host, token string) Backend {
		return ghBackend{Client: github.New(host, token), restClient: newRESTClient(host, token)}
	}
	return Env{
		Env:      ghshared.DefaultEnv(newBackend, func(repo *git.Repo) Local { return repo }),
		Checkout: github.Checkout,
		Confirm:  confirmDialog,
	}
}

func confirmDialog(win *mygo.Window, opts ConfirmOptions) bool {
	res, err := desktop.Message(mygo.MessageOptions{
		Parent:       win,
		Type:         mygo.MessageWarning,
		Message:      opts.Message,
		Detail:       opts.Detail,
		Buttons:      []string{opts.Action, "Cancel"},
		CancelButton: cancelButton,
	})
	return err == nil && res.Button == confirmButton
}
