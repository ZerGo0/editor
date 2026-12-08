package workspace

import (
	"strings"

	"github.com/ZerGo0/editor/internal/design/action"
	"github.com/ZerGo0/editor/internal/design/dialog"
	"github.com/ZerGo0/editor/internal/design/field"
	"github.com/ZerGo0/editor/internal/errtext"
	"github.com/egoist/mygo/ui"
)

const cancelLabel = "Cancel"

type prompt struct {
	open   bool
	title  string
	action string
	value  string
	err    string
	failed string
	submit func(string) error
}

func (w *Workspace) ask(title, action, value string, submit func(string) error) {
	w.prompt = prompt{open: true, title: title, action: action, value: value, submit: submit}
}

func (w *Workspace) promptView() {
	p := &w.prompt
	if !p.open {
		return
	}
	if p.err != "" && p.value != p.failed {
		p.err = ""
	}
	dialog.Modal(&p.open, p.title, dialog.Options{}, func() {
		input := field.TextInput(p.title, &p.value, field.InputOptions{AutoFocus: true, Error: p.err})
		var ok, cancel ui.Element
		dialog.Actions(func() {
			cancel = action.Button(cancelLabel, action.ButtonOptions{})
			ok = action.Button(p.action, action.ButtonOptions{Variant: action.Primary})
		})
		// TODO(mygo 1.0): Clicked() is gone: run the code in .OnClick(func() { … })
		switch {
		case cancel.Clicked():
			p.open = false
		case input.Submitted() || ok.Clicked():
			if err := p.submit(strings.TrimSpace(p.value)); err != nil {
				p.err, p.failed = errtext.Text(err), p.value
				return
			}
			p.open = false
		}
	})
}
