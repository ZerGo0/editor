package gitui

import (
	"github.com/ZerGo0/editor/internal/design/action"
	"github.com/ZerGo0/editor/internal/design/dialog"
	"github.com/ZerGo0/editor/internal/design/feedback"
	"github.com/ZerGo0/editor/internal/design/list"
	"github.com/ZerGo0/editor/internal/design/token"
	"github.com/ZerGo0/editor/internal/icons"
	"github.com/egoist/mygo/style"
	"github.com/egoist/mygo/ui"
)

const cancelLabel = "Cancel"

func secondary[V ui.StringValue](text V) ui.Element {
	return token.TextLabel.Apply(ui.Text(text)).Style(style.TextColor(token.Of().Text.Secondary))
}

func paragraph[V ui.StringValue](text V) ui.Element {
	return token.TextParagraph.Apply(ui.Text(text)).Style(style.TextColor(token.Of().Text.Secondary), style.Wrap(true))
}

func errorText[V ui.StringValue](text V) ui.Element {
	return token.TextLabel.Apply(ui.Text(text)).Style(style.TextColor(token.Of().Severity.Error), style.Wrap(true)).Role(ui.RoleAlert)
}

func emptyState(title, detail string) {
	feedback.Empty(feedback.EmptyOptions{Title: title, Message: detail})
}

func errorState(title string, err error, retry func()) {
	feedback.Error(title, describe(err), retry)
}

func button(label string, disabled func() bool, onClick func()) ui.Element {
	return action.Button(label, action.ButtonOptions{Disabled: disabled}).OnClick(onClick)
}

func primaryButton(label string, disabled func() bool, onClick func()) ui.Element {
	return action.Button(label, action.ButtonOptions{Variant: action.Primary, Disabled: disabled}).OnClick(onClick)
}

func smallButton(label string, disabled func() bool, onClick func()) ui.Element {
	return action.Button(label, action.ButtonOptions{Small: true, Disabled: disabled}).OnClick(onClick)
}

func iconButton(label string, svg *ui.SVG, disabled func() bool, onClick func(), keys ...string) ui.Element {
	opts := action.IconOptions{Disabled: disabled}
	if len(keys) > 0 {
		opts.Keys = keys[0]
	}
	return action.IconButton(svg, label, opts).OnClick(onClick)
}

func dialogButtons(cancel func(), label string, disabled func() bool, ok func()) {
	dialog.Actions(func() {
		button(cancelLabel, nil, cancel)
		primaryButton(label, disabled, ok)
	})
}

func modal(open *ui.Signal[bool], title string, width token.Size, body func()) {
	dialog.Modal(open, title, dialog.Options{Width: width}, body)
}

func boxedList[T any, K comparable, V list.Items[T]](items V, key func(T) K, o list.ViewOptions[T, K], item func(T) list.Item) *ui.ListElement[T, K] {
	var l *ui.ListElement[T, K]
	boxFrame(func() { l = list.View(items, key, o, item) })
	return l
}

func boxFrame(body func()) {
	bordered(ui.Column().Style(style.Width(style.Fill), style.Height(token.ListHeightMax.Px()))).Children(body)
}

func bordered(el ui.Element) ui.Element {
	return el.Style(style.Radius(token.RadiusControl.Px()), style.Overflow(style.Clip), style.BorderWidth(token.BorderWidth.Px()), style.BorderColor(token.Of().Border.Input))
}

func changedFileItem(rel string, code byte, open func(preview, focus bool)) list.Item {
	name, dir := splitPath(rel)
	return list.Item{
		Label:         name,
		Description:   dir,
		Git:           gitStatus(code),
		Strike:        code == codeDeleted,
		Tooltip:       rel + " \u2022 " + statusName(code),
		Leading:       func() { icons.FileIcon(name, false, false, token.IconSize.Px()) },
		OnClick:       func() { open(true, false) },
		OnDoubleClick: func() { open(false, true) },
	}
}

func toolbarRow(label string, children func()) ui.Element {
	return sizedToolbarRow(label, token.ToolbarHeight.Px(), children)
}

func sizedToolbarRow(label string, height float32, children func()) ui.Element {
	p := token.Of()
	row := ui.Row().Style(style.Width(style.Fill), style.MinWidth(0), style.Height(height), style.NoShrink(true), style.Padding(0, token.PadRow.Px()), style.Gap(token.GapControl.Px()), style.Align(style.Center)).Role(ui.RoleToolbar).Label(label).Children(children)
	ui.Box().Style(style.Width(style.Fill), style.Height(token.BorderWidth.Px()), style.NoShrink(true), style.Background(p.Border.Default)).AccessHidden(true)
	return row
}
