package workspace

import (
	"maps"
	"slices"

	"github.com/ZerGo0/editor/internal/design/action"
	"github.com/ZerGo0/editor/internal/design/chrome"
	"github.com/ZerGo0/editor/internal/design/pane"
	"github.com/ZerGo0/editor/internal/design/token"
	"github.com/ZerGo0/editor/internal/icons"
	"github.com/ZerGo0/editor/internal/session"
	s "github.com/egoist/mygo/style"
	"github.com/egoist/mygo/ui"
)

const (
	doubleClickCount      = 2
	ExplorerView          = "explorer"
	defaultPanelPercent   = 70
	defaultSidePanel      = 65
	panelLabel            = "Panel"
	togglePanelPositionID = "workbench.action.togglePanelPosition"
	maximizePanelLabel    = "Maximize Panel Size"
	restorePanelLabel     = "Restore Panel Size"
	closePanelLabel       = "Close Panel"
	panelRightLabel       = "Move Panel Right"
	panelBottomLabel      = "Move Panel to Bottom"
	panelMoreLabel        = "Views and More Actions..."
)

type toolView struct {
	id, title string
	command   string
	icon      *ui.SVG
	view      func()
	badge     func() int
	badgeTip  func(n int) string
	actions   func()
	focus     func() bool
}

type toolState struct {
	side         *ui.Signal[string]
	sideViews    []toolView
	panels       []toolView
	panelHidden  *ui.Signal[bool]
	panel        *ui.Signal[string]
	panelPercent *ui.Signal[float32]
	panelMax     *ui.Signal[bool]
	panelRight   *ui.Signal[bool]
	sidePercent  *ui.Signal[float32]
	hiddenViews  *ui.Signal[map[string]bool]
	openSel      *ui.Signal[int]
	revealed     string
	collapsed    map[string]bool
}

type panelMode struct {
	kind  panelKind
	right bool
}

type panelKind uint8

const (
	panelNone panelKind = iota
	panelMaximized
	panelSplit
)

func newBoolMap(keys []string) *ui.Signal[map[string]bool] {
	m := map[string]bool{}
	for _, id := range keys {
		m[id] = true
	}
	return ui.NewSignalFunc(m, maps.Equal[map[string]bool])
}

func (w *Workspace) initTools(saved session.Project) {
	t := &w.tools
	t.sideViews = []toolView{{id: ExplorerView, title: "Explorer", command: "workbench.view.explorer", icon: icons.Explorer, view: w.explorerView, badge: w.unsavedCount, badgeTip: unsavedTip,
		focus: w.focusExplorerTree}}
	t.side = ui.NewSignal(cmpOr(saved.SideView, ExplorerView))
	t.collapsed = map[string]bool{}
	for _, id := range saved.Collapsed {
		t.collapsed[id] = true
	}
	t.hiddenViews = newBoolMap(saved.HiddenViews)
	w.statusHidden = newBoolMap(saved.StatusHidden)
	sidePercent := float32(defaultSidePanel)
	if saved.PanelSide > 0 {
		sidePercent = saved.PanelSide
	}
	panelPercent := saved.PanelPercent
	if panelPercent <= 0 {
		panelPercent = defaultPanelPercent
	}
	t.sidePercent = ui.NewSignal(sidePercent)
	t.panelPercent = ui.NewSignal(panelPercent)
	t.panelRight = ui.NewSignal(saved.PanelRight)
	t.panelHidden = ui.NewSignal(!saved.PanelOpen)
	t.panel = ui.NewSignal(saved.Panel)
	t.panelMax = ui.NewSignal(saved.PanelMax && saved.PanelOpen)
	t.openSel = ui.NewSignal(noOpenEditor)
	w.setCollapsed(&w.explorerPanes, openEditorsPane, !saved.OpenEditors)
}

func (w *Workspace) panelOpen() bool {
	return !w.tools.panelHidden.Get()
}

func (w *Workspace) setCollapsed(st *pane.StackState, id string, collapsed bool) {
	next := maps.Clone(st.Collapsed.Peek())
	if next == nil {
		next = map[string]bool{}
	}
	next[id] = collapsed
	st.Collapsed.Set(next)
}

func (w *Workspace) expandExplorer() {
	w.setCollapsed(&w.explorerPanes, foldersPane, false)
}

func cmpOr(a, b string) string {
	if a != "" {
		return a
	}
	return b
}

func (w *Workspace) snapshotTools(p *session.Project) {
	t := &w.tools
	w.syncGitHubCollapsed()
	p.SideView, p.PanelOpen, p.Panel, p.PanelPercent = t.side.Peek(), !t.panelHidden.Peek(), t.panel.Peek(), t.panelPercent.Peek()
	p.PanelRight, p.OpenEditors, p.PanelSide, p.PanelMax = t.panelRight.Peek(), !w.explorerPanes.Collapsed.Peek()[openEditorsPane], t.sidePercent.Peek(), t.panelMax.Peek()
	p.Collapsed, p.HiddenViews, p.StatusHidden = trueKeys(t.collapsed), trueKeys(t.hiddenViews.Peek()), trueKeys(w.statusHidden.Peek())
}

func trueKeys(m map[string]bool) []string {
	var out []string
	for k, on := range m {
		if on {
			out = append(out, k)
		}
	}
	slices.Sort(out)
	return out
}

func (w *Workspace) addSideView(v toolView) {
	w.tools.sideViews = append(w.tools.sideViews, v)
}

func (w *Workspace) addPanel(v toolView) {
	w.tools.panels = append(w.tools.panels, v)
}

func findView(views []toolView, id string) *toolView {
	for i := range views {
		if views[i].id == id {
			return &views[i]
		}
	}
	if len(views) > 0 {
		return &views[0]
	}
	return nil
}

func (w *Workspace) ShowSideView(id string) {
	w.sidebarHidden.Set(false)
	w.tools.side.Set(id)
	if w.tools.hiddenViews.Peek()[id] {
		w.setViewHidden(id, false)
	}
}

func (w *Workspace) FocusPanel(id string) {
	w.ShowPanel(id)
	w.focusPart(partPanel)
}

func (w *Workspace) panelShows(id string) bool {
	return w.panelOpen() && w.tools.panel.Peek() == id
}

func (w *Workspace) ShowPanel(id string) {
	if w.panelShows(id) {
		return
	}
	w.tools.panelHidden.Set(false)
	w.tools.panel.Set(id)
}

func (w *Workspace) TogglePanel() {
	w.tools.panelHidden.Update(func(hidden bool) bool { return !hidden })
}

func (w *Workspace) ToggleMaximizedPanel() {
	w.tools.panelHidden.Set(false)
	w.tools.panelMax.Update(func(max bool) bool { return !max })
}

func (w *Workspace) TogglePanelPosition() {
	w.tools.panelRight.Update(func(right bool) bool { return !right })
	w.tools.panelHidden.Set(false)
}

func (w *Workspace) watchPanelClosed() {
	started := false
	ui.Watch(w.tools.panelHidden.Get, func(hidden, was bool) {
		if started && hidden && !was {
			w.tools.panelMax.Set(false)
			w.focusTab.Set(w.active.ActiveTab())
		}
		started = true
	})
}

func (w *Workspace) panelModeOf() panelMode {
	t := &w.tools
	switch {
	case len(t.panels) == 0:
		return panelMode{}
	case w.panelOpen() && t.panelMax.Get():
		return panelMode{kind: panelMaximized}
	}
	return panelMode{kind: panelSplit, right: t.panelRight.Get()}
}

func (w *Workspace) withPanel(editors func()) {
	ui.DynamicOn(w.panelModeOf, func(m panelMode) {
		switch m.kind {
		case panelNone:
			ui.Column().Style(s.Grow(1), s.Width(s.Fill), s.MinHeight(0), s.MinWidth(0)).Children(editors)
		case panelMaximized:
			ui.Column().Style(s.Grow(1), s.Width(s.Fill), s.MinHeight(0), s.MinWidth(0)).Children(func() { w.panelView(false) })
		default:
			w.panelSplit(m.right, editors).Style(s.Grow(1), s.Width(s.Fill), s.MinWidth(0), s.MinHeight(0))
		}
	})
}

func (w *Workspace) panelIndex() int {
	id := w.tools.panel.Get()
	v := findView(w.tools.panels, id)
	if v == nil {
		return -1
	}
	return slices.IndexFunc(w.tools.panels, func(t toolView) bool { return t.id == v.id })
}

func (w *Workspace) panelTabs() []chrome.ViewTab {
	w.activity.Get()
	tabs := make([]chrome.ViewTab, len(w.tools.panels))
	for i, t := range w.tools.panels {
		tabs[i] = chrome.ViewTab{Title: t.title, Keys: w.keyLabel(t.command)}
		if t.badge != nil {
			tabs[i].Badge = t.badge()
		}
	}
	return tabs
}

func (w *Workspace) panelView(right bool) {
	p := token.Of()
	border := token.BorderWidth.Px()
	edge := s.BorderWidth(border, 0, 0, 0)
	if right {
		edge = s.BorderWidth(0, 0, 0, border)
	}
	col := ui.Column().Style(s.Width(s.Fill), s.Height(s.Fill), s.MinWidth(0), s.Background(p.Layer.Panel), s.BorderColor(p.Border.Default), edge).
		Role(ui.RoleRegion).Label(panelLabel)
	w.trackFocus(col, &w.focus.panel, nil)
	col.Children(func() {
		header := ui.Row().Style(s.Height(token.ViewTitleHeight.Px()-token.BorderWidth.Px()), s.NoShrink(true), s.Width(s.Fill), s.MinWidth(0), s.Overflow(s.Clip), s.Padding(0, token.PadRow.Px()), s.Gap(token.GapInline.Px()), s.Align(s.Center))
		header.Children(func() {
			selected := ui.NewSignal(0)
			ui.Watch(w.panelIndex, func(i, _ int) { selected.Set(i) })
			ui.ScrollView().Style(s.Direction(s.Horizontal), s.Overflow(s.ScrollX), s.Shrink(1), s.MinWidth(0), s.Height(s.Fill)).Children(func() {
				viewTabs := chrome.ViewTabs(panelLabel, selected, w.panelTabs, func(i int) {
					if i >= 0 && i < len(w.tools.panels) {
						w.tools.panel.Set(w.tools.panels[i].id)
					}
				})
				w.takeFocus(partPanel, viewTabs)
			})
			ui.Box().Style(s.Grow(1), s.Height(s.Fill), s.MinWidth(0)).OnPointer(func(ev ui.PointerEvent) {
				if ev.Kind == ui.PointerPress && ev.Clicks == doubleClickCount {
					w.ToggleMaximizedPanel()
				}
			})
			ui.DynamicOn(w.tools.panel.Get, func(id string) {
				if v := findView(w.tools.panels, id); v != nil && v.actions != nil {
					ui.Row().Style(s.Shrink(1), s.MinWidth(0), s.Overflow(s.Clip), s.Height(s.Fill), s.Gap(token.GapTight.Px()), s.Align(s.Center)).Children(v.actions)
				}
			})
			pane.Separator(true)
			w.panelActions()
		})
		header.ContextMenu(w.panelMenu)
		ui.Column().Style(s.Grow(1), s.Width(s.Fill), s.MinHeight(0), s.MinWidth(0), s.Overflow(s.Clip)).Children(func() {
			ui.DynamicOn(w.tools.panel.Get, func(id string) {
				if v := findView(w.tools.panels, id); v != nil {
					ui.Column().Key("panel-view-"+v.id).Style(s.Grow(1), s.Width(s.Fill), s.MinHeight(0), s.MinWidth(0), s.Overflow(s.Clip)).Children(v.view)
				}
			})
		})
	})
}

func (w *Workspace) panelActions() {
	t := &w.tools
	action.MenuIconButton(icons.More, panelMoreLabel, action.IconOptions{ID: "panel-more"}, w.panelMenu)
	ui.DynamicOn(t.panelRight.Get, func(right bool) {
		posIcon, posLabel := icons.SidebarRight, panelRightLabel
		if right {
			posIcon, posLabel = icons.Panel, panelBottomLabel
		}
		w.iconButton(posIcon, posLabel, togglePanelPositionID, nil, w.TogglePanelPosition)
	})
	ui.DynamicOn(t.panelMax.Get, func(max bool) {
		maxIcon, maxLabel := icons.ChevronUp, maximizePanelLabel
		if max {
			maxIcon, maxLabel = icons.ChevronDown, restorePanelLabel
		}
		w.iconButton(maxIcon, maxLabel, "workbench.action.toggleMaximizedPanel", nil, w.ToggleMaximizedPanel)
	})
	w.iconButton(icons.Close, closePanelLabel, togglePanelID, nil, w.TogglePanel)
}

func (w *Workspace) panelMenu(m *ui.Menu) {
	for _, p := range w.tools.panels {
		m.Item(p.title).Radio(p.id == w.tools.panel.Peek()).OnClick(func() {
			w.tools.panel.Set(p.id)
		})
	}
	m.Separator()
	label := maximizePanelLabel
	if w.tools.panelMax.Peek() {
		label = restorePanelLabel
	}
	m.Item(label).OnClick(func() {
		w.ToggleMaximizedPanel()
	})
	pos := panelRightLabel
	if w.tools.panelRight.Peek() {
		pos = panelBottomLabel
	}
	w.commandItem(m, pos, togglePanelPositionID)
	w.commandItem(m, closePanelLabel, togglePanelID)
}
