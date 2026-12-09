package finder

import (
	"github.com/ZerGo0/editor/internal/design/action"
	"github.com/ZerGo0/editor/internal/design/dialog"
	"github.com/ZerGo0/editor/internal/design/field"
	"github.com/ZerGo0/editor/internal/design/picker"
	"github.com/ZerGo0/editor/internal/design/token"
	"github.com/ZerGo0/editor/internal/findwidget"
	s "github.com/egoist/mygo/style"
	"github.com/egoist/mygo/ui"
)

var (
	queryRowShape   = s.Of(s.Width(s.Fill), s.Align(s.Start), s.Gap(token.GapInline.Px()))
	queryFieldShape = s.Of(s.Grow(1), s.MinWidth(0), s.Gap(token.GapInline.Px()))
	replaceRowShape = s.Of(s.Width(s.Fill), s.Align(s.Start), s.Gap(token.GapInline.Px()))
	controlRowShape = s.Of(s.Height(token.ControlHeight.Px()), s.Align(s.Center), s.NoShrink(true))
	optionsRowShape = s.Of(s.Width(s.Fill), s.Align(s.Center), s.Gap(token.GapControl.Px()))
	growShape       = s.Of(s.Grow(1), s.MinWidth(0))
	scopes          = []action.Option[string]{{Value: ScopeProject, Label: ScopeProject}, {Value: ScopeDirectory, Label: ScopeDirectory}}
)

const (
	titleReplace       = "Replace in Files"
	replaceLabel       = "Replace"
	replaceAllLabel    = "Replace All"
	replaceFileLabel   = "Replace All in File"
	replaceKeys        = "⇧⌘1"
	toggleReplaceLabel = "Toggle Replace"
	maskLabel          = "File mask"
	maskPlaceholder    = "File mask, for example *.go, *.md"
	scopeSelectLabel   = "Scope"
	directoryLabel     = "Directory"
	directoryHint      = "Directory path"
	confirmHint        = "Open files change in their editors and stay unsaved. Other files are written to disk."
	cancelLabel        = "Cancel"
	replaceConfirmID   = "replace-confirm"
	replaceCancelID    = "replace-cancel"
)

func (d *Dialog) queryRow() {
	ui.Row().Style(queryRowShape).Children(func() {
		ui.DynamicOn(d.Tab, d.queryFields)
	})
}

func (d *Dialog) queryFields(tab Tab) {
	text := tab == TabText
	var toggles []field.Toggle
	if text {
		showReplace := d.st.showReplace
		action.ExpandButton(toggleReplaceLabel, showReplace.Get, action.IconOptions{KeepFocus: true}).OnClick(func() { showReplace.Set(!showReplace.Peek()) })
		toggles = findwidget.Toggles(d.st.matchCase, d.st.wholeWord, d.st.regex)
	}
	selectAll := d.selectAll
	d.selectAll = false
	ui.Column().Style(queryFieldShape).Children(func() {
		in := picker.Query(ui.Untrack(d.label), d.st.query, picker.QueryOptions{Placeholder: placeholder(tab), SelectAll: selectAll, Toggles: toggles, Error: d.queryError,
			Busy: d.barBusy, NoAutoFocus: d.focusWith, Multiline: text, TabMovesFocus: text, OnKeys: d.handleKeys})
		d.field.Set(in.Label(d.label))
		if text {
			ui.Show(d.st.showReplace.Get, d.replaceRow)
		}
	})
}

func (d *Dialog) replaceRow() {
	focus := d.focusWith
	d.focusWith = false
	ui.Row().Style(replaceRowShape).Children(func() {
		in := findwidget.Field(replaceLabel, d.st.with, findwidget.FieldOptions{Toggles: []field.Toggle{findwidget.PreserveCase(d.st.preserveCase)},
			AutoFocus: focus, OnSubmit: d.submitReplace})
		d.withField = in.Style(growShape)
		ui.Row().Style(controlRowShape).Children(func() {
			findwidget.ReplaceAll.Render(d.cannotReplace).OnClick(d.askReplaceAll)
		})
	})
}

func (d *Dialog) submitReplace(submit findwidget.Submit) {
	switch submit {
	case findwidget.CmdEnter:
		d.askReplaceAll()
	case findwidget.Enter:
		d.replaceSelected()
	}
}

func (d *Dialog) optionsRow() {
	ui.Row().Style(optionsRowShape).Children(func() {
		field.TextInput(maskLabel, d.st.mask, field.InputOptions{Placeholder: maskPlaceholder}).Style(growShape)
		action.Select(scopeSelectLabel, d.st.scope, scopes, action.SelectOptions{})
		ui.Show(func() bool { return d.st.scope.Get() == ScopeDirectory }, func() {
			field.TextInput(directoryLabel, d.st.directory, field.InputOptions{Placeholder: directoryHint}).Style(growShape)
		})
	})
}

func (d *Dialog) confirmView() {
	hint := "Replace " + plural(d.text.total, "occurrence") + " across " + plural(len(d.text.files), "file") + "? " + confirmHint
	dialog.Modal(d.confirm, replaceAllLabel, dialog.Options{Hint: hint}, func() {
		dialog.Actions(func() {
			action.Button(cancelLabel, action.ButtonOptions{ID: replaceCancelID}).OnClick(func() { d.confirm.Set(false) })
			action.Button(replaceAllLabel, action.ButtonOptions{Variant: action.Primary, ID: replaceConfirmID}).OnClick(func() {
				d.confirm.Set(false)
				d.replaceAll()
			})
		})
	})
}
