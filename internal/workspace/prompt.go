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

type promptSpec struct {
	title  string
	action string
}

type prompt struct {
	open   *ui.Signal[bool]
	spec   *ui.Signal[promptSpec]
	value  *ui.Signal[string]
	err    *ui.Signal[string]
	failed string
	submit func(string) error
}

func newPrompt() prompt {
	return prompt{open: ui.NewSignal(false), spec: ui.NewSignal(promptSpec{}), value: ui.NewSignal(""), err: ui.NewSignal("")}
}

func (w *Workspace) surfaceOpen() bool {
	return w.palette.IsOpen() || w.searchOpen() || w.prompt.open.Get() || w.noteCenter.Get() || w.tree.Editing() || w.gitDialogOpen()
}

func (w *Workspace) gitDialogOpen() bool {
	return w.git != nil && w.git.DialogOpen()
}

func (w *Workspace) ask(title, action, value string, submit func(string) error) {
	p := &w.prompt
	p.submit, p.failed = submit, ""
	p.err.Set("")
	p.value.Set(value)
	p.spec.Set(promptSpec{title: title, action: action})
	p.open.Set(true)
}

func (w *Workspace) promptView() {
	p := &w.prompt
	ui.Watch(p.value.Get, func(value, _ string) {
		if p.err.Peek() != "" && value != p.failed {
			p.err.Set("")
		}
	})
	ui.DynamicOn(p.spec.Get, func(spec promptSpec) {
		dialog.Modal(p.open, spec.title, dialog.Options{}, func() {
			submit := func() {
				value := p.value.Peek()
				if err := p.submit(strings.TrimSpace(value)); err != nil {
					p.err.Set(errtext.Text(err))
					p.failed = value
					return
				}
				p.open.Set(false)
			}
			field.TextInput(spec.title, p.value, field.InputOptions{AutoFocus: true, Error: p.err.Get}).OnSubmit(submit)
			dialog.Actions(func() {
				action.Button(cancelLabel, action.ButtonOptions{}).OnClick(func() { p.open.Set(false) })
				action.Button(spec.action, action.ButtonOptions{Variant: action.Primary}).OnClick(submit)
			})
		})
	})
}
