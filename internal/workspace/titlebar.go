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
	bar := c.TitleBar()
	left := func() float32 { return bar.Get().Left + token.PadRow.Px() }
	right := func() float32 { return bar.Get().Right + token.PadRow.Px() }
	row := ui.Row().Style(s.Height(token.TitleBarHeight.Px()), s.NoShrink(true), s.Width(s.Fill), s.Align(s.Center), s.Background(p.Layer.TitleBar), s.BorderColor(p.Border.Default),
		s.BorderWidth(0, 0, token.BorderWidth.Px(), 0), s.Dynamic(func() s.Attr { return s.Padding(token.BorderWidth.Px(), right(), 0, left()) })).DragWindow()
	row.Children(func() {
		ui.Box().Style(s.Grow(1), s.Basis(0))
		center := ui.Row().Style(s.Width(token.CommandCenterWidth.Px()), s.MaxWidth(s.Percent(halfPercent)), s.Shrink(1), s.MinWidth(0), s.Align(s.Center), s.Gap(token.GapInline.Px()))
		room := center.Size()
		center.Children(func() {
			chrome.NavButton(icons.ArrowLeft, navigateBackID, func(m *ui.Menu) { w.historyMenu(m, true) })
			chrome.NavButton(icons.ArrowRight, navigateFwdID, func(m *ui.Menu) { w.historyMenu(m, false) })
			ui.Show(func() bool {
				width := room.Get().Width
				return width == 0 || width >= commandCenterRoom()
			}, func() { chrome.CommandCenter(w.Name, searchID, w.titlePathMenu) })
		})
		ui.Row().Style(s.Grow(1), s.Justify(s.End), s.Align(s.Center), s.Gap(token.GapTight.Px()),
			s.Dynamic(func() s.Attr { return s.Basis(max(left()-right(), 0)) })).
			Role(ui.RoleToolbar).Label("Layout Controls").Children(func() {
			w.iconButton(icons.Sidebar, sidebarLabel, toggleSidebarID, func() bool { return !w.sidebarHidden.Get() }, w.ToggleSidebar)
			w.iconButton(icons.Panel, panelToggleLabel, togglePanelID, w.panelOpen, w.TogglePanel)
			w.iconButton(icons.Split, splitRightLabel, splitRightID, nil, func() { w.SplitEditor(layout.Right) })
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
		target := shown
		m.Item(name).ID(dir).OnClick(func() {
			w.revealInFinder(target)
		})
		shown = dir
		if filepath.Dir(dir) == dir {
			return
		}
	}
}
