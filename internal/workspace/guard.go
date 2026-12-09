package workspace

import (
	"errors"
	"log"

	"github.com/ZerGo0/editor/internal/applog"
	"github.com/ZerGo0/editor/internal/design/token"
	"github.com/ZerGo0/editor/internal/workspace/notices"
	"github.com/egoist/mygo/ui"
)

const (
	panicLoopBuilds  = 6
	openLogsFolderID = "workbench.action.openLogsFolder"
	panicTitle       = "Something went wrong"
	panicDetail      = "The editor recovered from an internal error. crash.log in the logs folder has the details."
	panicAction      = "Open Logs Folder"
	panicLoopTitle   = "This window keeps failing"
	panicLoopDetail  = "Save your changes, then close the window and open the folder again."
)

func (w *Workspace) View() {
	defer applog.Recover("window view", w.viewPanicked)
	w.view()
}

func (w *Workspace) viewPanicked(*applog.Panic) {
	w.failedBuilds++
	switch w.failedBuilds {
	case 1:
		w.ShowPanic()
	case panicLoopBuilds:
		if w.OnPanicLoop != nil {
			w.OnPanicLoop()
			return
		}
		w.ShowPanicLoop()
	}
}

func (w *Workspace) viewFailed(err error, reset func()) {
	var value any = err
	var stack []byte
	var pe *ui.PanicError
	if errors.As(err, &pe) {
		value, stack = pe.Value, pe.Stack
	}
	log.Printf("window view: panic: %v\n%s", value, stack)
	w.viewPanicked(&applog.Panic{Where: "window view", Value: value, Stack: stack})
	c := ui.Current()
	w.panicShown = true
	ui.OnCleanup(func() {
		w.panicShown = false
		c.Post(func() {
			if !w.panicShown {
				w.failedBuilds = 0
			}
		})
	})
	placeholderAction(panicTitle, panicDetail, tryAgainLabel, reset)
}

func (w *Workspace) ShowPanic() {
	w.notify(notices.Notice{Tone: token.ToneError, Title: panicTitle, Detail: panicDetail, Sticky: true,
		Actions: []notices.Action{{Label: panicAction, Run: func() { w.env.Commands.Run(openLogsFolderID, w.win) }}}})
}

func (w *Workspace) ShowPanicLoop() {
	w.notify(notices.Notice{Tone: token.ToneError, Title: panicLoopTitle, Detail: panicLoopDetail, Sticky: true})
}

func (w *Workspace) guarded(fn func()) func() {
	return func() {
		defer applog.Recover("window update", func(*applog.Panic) { w.ShowPanic() })
		fn()
	}
}
