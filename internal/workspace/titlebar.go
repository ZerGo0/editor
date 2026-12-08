package workspace

import (
	"path/filepath"

	"github.com/ZerGo0/editor/internal/design/chrome"
	"github.com/ZerGo0/editor/internal/design/token"
	"github.com/ZerGo0/editor/internal/icons"
	"github.com/ZerGo0/editor/internal/layout"
	"github.com/egoist/mygo"
	s "github.com/egoist/mygo/style"
	"github.com/egoist/mygo/ui"
)

const (
	halfPercent      = 50
	titleSeparator   = " - "
	navigateBackID   = "workbench.action.navigateBack"
	navigateFwdID    = "workbench.action.navigateForward"
	searchID         = "workbench.action.searchEverywhere"
	toggleSidebarID  = "workbench.action.toggleSidebarVisibility"
	togglePanelID    = "workbench.action.togglePanel"
	splitRightID     = "workbench.action.splitEditorRight"
	splitRightLabel  = "Split Right"
	sidebarLabel     = "Toggle Primary Side Bar"
	panelToggleLabel = "Toggle Panel"
	trafficLightSize = 14
)

func TrafficLightPosition() *mygo.Point {
	inset := (TitleBarHeight - trafficLightSize) / 2
	return &mygo.Point{X: inset, Y: inset}
}

func (w *Workspace) titleBar() {
	c := ui.Current()
	p := token.Of()
	// TODO(mygo 1.0): c.TitleBar() returns a ui.Reader[ui.TitleBar] in 1.0: read it with Get in a binding to follow it
	bar := c.TitleBar()
	left, right := bar.Left+token.PadRow.Px(), bar.Right+token.PadRow.Px()
	// TODO(mygo 1.0): .Height(token.TitleBarHeight.Px()) became an attribute of a style made once, as the view runs once: if it changes, give the attribute a signal or a function reading signals, s.Height(func() … {…}), or the style s.Dynamic(func() s.Attr {…})
	// TODO(mygo 1.0): .Padding(token.BorderWidth.Px()) became an attribute of a style made once, as the view runs once: if it changes, give the attribute a signal or a function reading signals, s.Padding(func() … {…}), or the style s.Dynamic(func() s.Attr {…})
	// TODO(mygo 1.0): .Background(p.Layer.TitleBar) became an attribute of a style made once, as the view runs once: if it changes, give the attribute a signal or a function reading signals, s.Background(func() … {…}), or the style s.Dynamic(func() s.Attr {…})
	// TODO(mygo 1.0): .BorderWidth(token.BorderWidth.Px()) became an attribute of a style made once, as the view runs once: if it changes, give the attribute a signal or a function reading signals, s.BorderWidth(func() … {…}), or the style s.Dynamic(func() s.Attr {…})
	// TODO(mygo 1.0): .BorderColor(p.Border.Default) became an attribute of a style made once, as the view runs once: if it changes, give the attribute a signal or a function reading signals, s.BorderColor(func() … {…}), or the style s.Dynamic(func() s.Attr {…})
	row := ui.Row().Style(s.Height(token.TitleBarHeight.Px()), s.NoShrink(true), s.Width(s.Fill), s.Align(s.Center), s.Padding(token.BorderWidth.Px(), right, 0, left), s.Background(p.Layer.TitleBar), s.BorderColor(p.Border.Default), s.BorderWidth(0, 0, token.BorderWidth.Px(), 0)).DragWindow()
	row.Children(func() {
		ui.Box().Style(s.Grow(1), s.Basis(0))
		// TODO(mygo 1.0): .Width(token.CommandCenterWidth.Px()) became an attribute of a style made once, as the view runs once: if it changes, give the attribute a signal or a function reading signals, s.Width(func() … {…}), or the style s.Dynamic(func() s.Attr {…})
		// TODO(mygo 1.0): .Gap(token.GapInline.Px()) became an attribute of a style made once, as the view runs once: if it changes, give the attribute a signal or a function reading signals, s.Gap(func() … {…}), or the style s.Dynamic(func() s.Attr {…})
		center := ui.Row().Style(s.Width(token.CommandCenterWidth.Px()), s.MaxWidth(s.Percent(halfPercent)), s.Shrink(1), s.MinWidth(0), s.Align(s.Center), s.Gap(token.GapInline.Px()))
		room := center.Bounds().W
		center.Children(func() {
			chrome.NavButton(icons.ArrowLeft, navigateBackID, func(m *ui.Menu) { w.historyMenu(m, true) })
			chrome.NavButton(icons.ArrowRight, navigateFwdID, func(m *ui.Menu) { w.historyMenu(m, false) })
			if room == 0 || room >= commandCenterRoom() {
				chrome.CommandCenter(w.Name, searchID, w.titlePathMenu)
			}
		})
		// TODO(mygo 1.0): .Basis(max(left-right, 0)) became an attribute of a style made once, as the view runs once: if it changes, give the attribute a signal or a function reading signals, s.Basis(func() … {…}), or the style s.Dynamic(func() s.Attr {…})
		// TODO(mygo 1.0): .Gap(token.GapTight.Px()) became an attribute of a style made once, as the view runs once: if it changes, give the attribute a signal or a function reading signals, s.Gap(func() … {…}), or the style s.Dynamic(func() s.Attr {…})
		ui.Row().Style(s.Grow(1), s.Basis(max(left-right, 0)), s.Justify(s.End), s.Align(s.Center), s.Gap(token.GapTight.Px())).
			Role(ui.RoleToolbar).Label("Layout Controls").Children(func() {
			w.iconButton(icons.Sidebar, sidebarLabel, toggleSidebarID, !w.sidebarHidden, w.ToggleSidebar)
			w.iconButton(icons.Panel, panelToggleLabel, togglePanelID, w.tools.panelOpen, w.TogglePanel)
			w.iconButton(icons.Split, splitRightLabel, splitRightID, false, func() { w.SplitEditor(layout.Right) })
		})
	})
}

func commandCenterRoom() float32 {
	return 2*(token.IconButtonSize.Px()+token.GapInline.Px()) + token.CommandCenterMinWidth.Px()
}

type titleState struct {
	text, file string
}

func (w *Workspace) syncTitle() {
	if w.win == nil {
		return
	}
	title, file := w.Name, ""
	if t := w.active.ActiveTab(); t != nil {
		title = w.tabTitle(t.Path) + titleSeparator + w.Name
		if onDisk(t.Path) {
			file = t.Path
		}
	}
	if title != w.title.text {
		w.title.text = title
		w.win.SetTitle(title)
	}
	if file != w.title.file {
		w.title.file = file
		w.win.SetRepresentedFile(file)
	}
}

func (w *Workspace) titlePathMenu(m *ui.Menu) {
	p := w.Root
	if t := w.active.ActiveTab(); t != nil && onDisk(t.Path) {
		p = t.Path
	}
	shown := p
	for dir := p; ; dir = filepath.Dir(dir) {
		name := filepath.Base(dir)
		m.Item(name).ID(dir).OnClick(func() {
			w.revealInFinder(shown)
		})
		shown = dir
		if filepath.Dir(dir) == dir {
			return
		}
	}
}
