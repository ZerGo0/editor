package workspace

import (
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

// TODO(mygo 1.0): ui.ListState is gone: List takes items, a key and a row function; selection is a *ui.Signal[K] or a *ui.Set[K]
type toolState struct {
	side              string
	sideViews         []toolView
	panels            []toolView
	panelOpen         bool
	panel             string
	panelPercent      float32
	panelMax          bool
	panelRight        bool
	sidePercent       float32
	hiddenViews       map[string]bool
	explorerCollapsed bool
	openEditors       bool
	openList          ui.ListState
	openRow           int
	revealed          string
	collapsed         map[string]bool
}

func (w *Workspace) initTools(saved session.Project) {
	w.tools.sideViews = []toolView{{id: ExplorerView, title: "Explorer", command: "workbench.view.explorer", icon: icons.Explorer, view: w.explorerView, badge: w.unsavedCount, badgeTip: unsavedTip,
		focus: w.focusExplorerTree}}
	w.tools.side = cmpOr(saved.SideView, ExplorerView)
	w.tools.collapsed = map[string]bool{}
	for _, id := range saved.Collapsed {
		w.tools.collapsed[id] = true
	}
	w.tools.hiddenViews = map[string]bool{}
	for _, id := range saved.HiddenViews {
		w.tools.hiddenViews[id] = true
	}
	for _, id := range saved.StatusHidden {
		w.statusHidden[id] = true
	}
	w.tools.openEditors, w.tools.panelRight, w.tools.sidePercent = saved.OpenEditors, saved.PanelRight, defaultSidePanel
	if saved.PanelSide > 0 {
		w.tools.sidePercent = saved.PanelSide
	}
	w.tools.panelOpen, w.tools.panel, w.tools.panelMax = saved.PanelOpen, saved.Panel, saved.PanelMax && saved.PanelOpen
	w.tools.panelPercent = saved.PanelPercent
	if w.tools.panelPercent <= 0 {
		w.tools.panelPercent = defaultPanelPercent
	}
}

func cmpOr(a, b string) string {
	if a != "" {
		return a
	}
	return b
}

func (w *Workspace) snapshotTools(p *session.Project) {
	p.SideView, p.PanelOpen, p.Panel, p.PanelPercent = w.tools.side, w.tools.panelOpen, w.tools.panel, w.tools.panelPercent
	p.PanelRight, p.OpenEditors, p.PanelSide, p.PanelMax = w.tools.panelRight, w.tools.openEditors, w.tools.sidePercent, w.tools.panelMax
	p.Collapsed, p.HiddenViews, p.StatusHidden = trueKeys(w.tools.collapsed), trueKeys(w.tools.hiddenViews), trueKeys(w.statusHidden)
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
	w.sidebarHidden = false
	w.tools.side = id
	if w.tools.hiddenViews[id] {
		w.tools.hiddenViews[id] = false
	}
}

func (w *Workspace) FocusPanel(id string) {
	w.ShowPanel(id)
	w.focusPart(partPanel)
}

func (w *Workspace) ShowPanel(id string) {
	if w.tools.panelOpen && w.tools.panel == id {
		return
	}
	w.tools.panelOpen, w.tools.panel = true, id
}

func (w *Workspace) TogglePanel() {
	w.tools.panelOpen = !w.tools.panelOpen
	if !w.tools.panelOpen {
		w.tools.panelMax = false
		w.focusTab = w.active.ActiveTab()
	}
}

func (w *Workspace) ToggleMaximizedPanel() {
	w.tools.panelOpen = true
	w.tools.panelMax = !w.tools.panelMax
}

func (w *Workspace) TogglePanelPosition() {
	w.tools.panelRight = !w.tools.panelRight
	w.tools.panelOpen = true
}

func (w *Workspace) withPanel(editors func()) {
	// TODO(mygo 1.0): this switch runs once, as the view is made: if it depends on state, use ui.Show, ui.For or ui.Dynamic
	switch {
	case len(w.tools.panels) == 0:
		ui.Column().Style(s.Grow(1), s.Width(s.Fill), s.MinHeight(0), s.MinWidth(0)).Children(editors)
	case w.tools.panelOpen && w.tools.panelMax:
		ui.Column().Style(s.Grow(1), s.Width(s.Fill), s.MinHeight(0), s.MinWidth(0)).Children(func() { w.panelView() })
	default:
		w.panelSplit(editors).Style(s.Grow(1), s.Width(s.Fill), s.MinWidth(0), s.MinHeight(0))
	}
}

func (w *Workspace) panelView() {
	p := token.Of()
	v := findView(w.tools.panels, w.tools.panel)
	// TODO(mygo 1.0): .Background(p.Layer.Panel) became an attribute of a style made once, as the view runs once: if it changes, give the attribute a signal or a function reading signals, s.Background(func() … {…}), or the style s.Dynamic(func() s.Attr {…})
	// TODO(mygo 1.0): .BorderColor(p.Border.Default) became an attribute of a style made once, as the view runs once: if it changes, give the attribute a signal or a function reading signals, s.BorderColor(func() … {…}), or the style s.Dynamic(func() s.Attr {…})
	col := ui.Column().Style(s.Width(s.Fill), s.Height(s.Fill), s.MinWidth(0), s.Background(p.Layer.Panel), s.BorderColor(p.Border.Default)).Role(ui.RoleRegion).Label(panelLabel)
	if w.tools.panelRight {
		// TODO(mygo 1.0): .BorderWidth is an attribute now: put s.BorderWidth(…) in the element's Style, given a signal or a function of the state
		col.BorderWidth(0, 0, 0, token.BorderWidth.Px())
	} else {
		// TODO(mygo 1.0): .BorderWidth is an attribute now: put s.BorderWidth(…) in the element's Style, given a signal or a function of the state
		col.BorderWidth(token.BorderWidth.Px(), 0, 0, 0)
	}
	w.focus.panel = col.FocusWithin()
	col.Children(func() {
		// TODO(mygo 1.0): .Height(token.ViewTitleHeight.Px() - token.BorderWidth.Px()) became an attribute of a style made once, as the view runs once: if it changes, give the attribute a signal or a function reading signals, s.Height(func() … {…}), or the style s.Dynamic(func() s.Attr {…})
		// TODO(mygo 1.0): .Padding(token.PadRow.Px()) became an attribute of a style made once, as the view runs once: if it changes, give the attribute a signal or a function reading signals, s.Padding(func() … {…}), or the style s.Dynamic(func() s.Attr {…})
		// TODO(mygo 1.0): .Gap(token.GapInline.Px()) became an attribute of a style made once, as the view runs once: if it changes, give the attribute a signal or a function reading signals, s.Gap(func() … {…}), or the style s.Dynamic(func() s.Attr {…})
		header := ui.Row().Style(s.Height(token.ViewTitleHeight.Px()-token.BorderWidth.Px()), s.NoShrink(true), s.Width(s.Fill), s.MinWidth(0), s.Overflow(s.Clip), s.Padding(0, token.PadRow.Px()), s.Gap(token.GapInline.Px()), s.Align(s.Center))
		header.Children(func() {
			selected := slices.IndexFunc(w.tools.panels, func(t toolView) bool { return t.id == v.id })
			tabs := make([]chrome.ViewTab, len(w.tools.panels))
			for i, t := range w.tools.panels {
				tabs[i] = chrome.ViewTab{Title: t.title, Keys: w.keyLabel(t.command)}
				if t.badge != nil {
					tabs[i].Badge = t.badge()
				}
			}
			ui.ScrollView().Style(s.Direction(s.Horizontal), s.Overflow(s.ScrollX), s.Shrink(1), s.MinWidth(0), s.Height(s.Fill)).Children(func() {
				viewTabs := chrome.ViewTabs(panelLabel, &selected, tabs)
				w.takeFocus(partPanel, viewTabs)
				if viewTabs.Changed() {
					w.tools.panel = w.tools.panels[selected].id
				}
			})
			gap := ui.Box().Style(s.Grow(1), s.Height(s.Fill), s.MinWidth(0))
			// TODO(mygo 1.0): DoubleClicked() is gone: use .OnPointer and the event's click count
			if gap.DoubleClicked() {
				w.ToggleMaximizedPanel()
			}
			// TODO(mygo 1.0): this if runs once, as the view is made: if it depends on state, use ui.Show, ui.For or ui.Dynamic
			if v.actions != nil {
				// TODO(mygo 1.0): .Gap(token.GapTight.Px()) became an attribute of a style made once, as the view runs once: if it changes, give the attribute a signal or a function reading signals, s.Gap(func() … {…}), or the style s.Dynamic(func() s.Attr {…})
				ui.Row().Style(s.Shrink(1), s.MinWidth(0), s.Overflow(s.Clip), s.Height(s.Fill), s.Gap(token.GapTight.Px()), s.Align(s.Center)).Children(func() { v.actions() })
			}
			pane.Separator(true)
			w.panelActions()
		})
		header.ContextMenu(w.panelMenu)
		ui.Column().Key("panel-view-"+v.id).Style(s.Grow(1), s.Width(s.Fill), s.MinHeight(0), s.MinWidth(0), s.Overflow(s.Clip)).Children(func() { v.view() })
	})
}

func (w *Workspace) panelActions() {
	posIcon, posLabel := icons.SidebarRight, panelRightLabel
	if w.tools.panelRight {
		posIcon, posLabel = icons.Panel, panelBottomLabel
	}
	action.MenuIconButton(icons.More, panelMoreLabel, action.IconOptions{ID: "panel-more"}, w.panelMenu)
	w.iconButton(posIcon, posLabel, togglePanelPositionID, false, w.TogglePanelPosition)
	maxIcon, maxLabel := icons.ChevronUp, maximizePanelLabel
	if w.tools.panelMax {
		maxIcon, maxLabel = icons.ChevronDown, restorePanelLabel
	}
	w.iconButton(maxIcon, maxLabel, "workbench.action.toggleMaximizedPanel", false, w.ToggleMaximizedPanel)
	w.iconButton(icons.Close, closePanelLabel, togglePanelID, false, w.TogglePanel)
}

func (w *Workspace) panelMenu(m *ui.Menu) {
	for _, p := range w.tools.panels {
		// TODO(mygo 1.0): this handler changes w.tools.panel, which the view now reads once: keep it in a signal (ui.NewSignal) and give the elements showing it the signal or a function
		m.Item(p.title).Radio(p.id == w.tools.panel).OnClick(func() {
			w.tools.panel = p.id
		})
	}
	m.Separator()
	label := maximizePanelLabel
	if w.tools.panelMax {
		label = restorePanelLabel
	}
	m.Item(label).OnClick(func() {
		w.ToggleMaximizedPanel()
	})
	pos := panelRightLabel
	if w.tools.panelRight {
		pos = panelBottomLabel
	}
	w.commandItem(m, pos, togglePanelPositionID)
	w.commandItem(m, closePanelLabel, togglePanelID)
}
