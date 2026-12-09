package pane

import (
	"github.com/ZerGo0/editor/internal/design/token"
	s "github.com/egoist/mygo/style"
	"github.com/egoist/mygo/ui"
)

var toolbarRow = s.Of(s.Height(token.ToolbarHeight.Px()), s.Gap(token.GapTight.Px()), s.Align(s.Center), s.NoShrink(true))

func Toolbar(label string, children func()) ui.Element {
	return ui.Row().Style(toolbarRow).Role(ui.RoleToolbar).Label(label).FocusGroup(ui.Horizontal).Children(children)
}

func Separator(vertical bool) ui.Element {
	p := token.Of()
	line := ui.Box().Style(s.Background(p.Border.Default), s.NoShrink(true)).Role(ui.RoleSeparator)
	if vertical {
		return line.Style(s.Width(token.BorderWidth.Px()), s.Height(token.IconSize.Px()), s.Margin(0, token.GapInline.Px()))
	}
	return line.Style(s.Height(token.BorderWidth.Px()), s.Width(s.Fill))
}
