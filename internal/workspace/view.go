package workspace

import (
	"github.com/ZerGo0/editor/internal/design"
	"github.com/ZerGo0/editor/internal/design/token"
	"github.com/ZerGo0/editor/internal/layout"
	"github.com/ZerGo0/editor/internal/settings"
	"github.com/egoist/mygo/style"
	"github.com/egoist/mygo/ui"
)

const mainLabel = "Editor"

var appearances = map[string]design.Appearance{
	settings.ThemeLight:     design.AppearanceLight,
	settings.ThemeDark:      design.AppearanceDark,
	settings.ThemeHighLight: design.AppearanceLight,
	settings.ThemeHighDark:  design.AppearanceDark,
}

func ApplyTheme(s *settings.Store) *token.Palette {
	theme := s.String(settings.ColorTheme)
	high := theme == settings.ThemeHighDark || theme == settings.ThemeHighLight
	return design.Apply(design.Settings{Appearance: appearances[theme], HighContrast: high, FollowHighContrast: s.Bool(settings.AutoDetectContrast), SystemAccent: true})
}

func (w *Workspace) view() {
	c := ui.Current()
	w.frames.BuildStarted()
	w.runPendingUpdates()
	c.SetZoom(w.zoom())
	p := ApplyTheme(w.env.Settings)
	// TODO(mygo 1.0): .Background(p.Layer.Editor) became an attribute of a style made once, as the view runs once: if it changes, give the attribute a signal or a function reading signals, s.Background(func() … {…}), or the style s.Dynamic(func() s.Attr {…})
	c.Root().Style(style.Background(p.Layer.Editor)).DrawOver(func(*ui.Painter, ui.Rect) { w.frames.Painted() })
	w.syncEdited()
	w.syncTitle()
	w.updateProblems()
	w.codeTheme = p.CodeTheme()
	root := c.Root().TabStop(false).FocusRing(false).Role(ui.RoleNone).ObserveInput(w.observeInput)
	w.keys.rootFocus = root.Focused()
	if w.active.ActiveTab() == nil && !root.FocusWithin() {
		// TODO(mygo 1.0): .Focus() gives the focus once and returns nothing in 1.0 (called every frame, it kept it): in a view, .AutoFocus(); from a handler, el.Focus()
		root.Focus()
	}
	w.syncGoToLine()
	w.nextDiffFrame()
	w.shortcuts(scopeMain)
	w.focusedTab = nil
	w.trackNavigation()
	ui.Column().Style(style.Width(style.Fill), style.Height(style.Fill)).ObserveInput(w.observeMainKey).Children(func() {
		w.titleBar()
		ui.Row().Style(style.Grow(1), style.Width(style.Fill), style.MinHeight(0), style.Align(style.Stretch)).Children(func() {
			w.sidebarSplit().Style(style.Grow(1), style.Height(style.Fill), style.MinWidth(0))
		})
		w.statusBar()
	})
	w.endViewerFrame()
	w.gitFrame()
	w.autoSave(w.focusedTab)
	w.publishViewState()
	w.syncBackups()
	w.syncOutsideWatches()
	w.overlays()
	w.holdFocus()
	w.quickInputView()
	w.promptView()
	w.releaseFocus()
	w.showNotices()
	w.toastHost()
	w.endKeyFrame()
	w.publishStateChange()
}

func (w *Workspace) overlays() {
	if w.git != nil {
		w.git.Overlay()
	}
	if w.prs != nil {
		w.prs.Overlay()
	}
	w.peekView()
}

func (w *Workspace) syncEdited() {
	edited := w.HasUnsaved()
	if edited == w.edited || w.win == nil {
		return
	}
	w.edited = edited
	w.win.SetDocumentEdited(edited)
}

func (w *Workspace) main() {
	// TODO(mygo 1.0): .Background(token.Of().Layer.Editor) became an attribute of a style made once, as the view runs once: if it changes, give the attribute a signal or a function reading signals, s.Background(func() … {…}), or the style s.Dynamic(func() s.Attr {…})
	ui.Column().Style(style.Width(style.Fill), style.Height(style.Fill), style.MinWidth(0), style.Background(token.Of().Layer.Editor)).Role(ui.RoleMain).Label(mainLabel).Children(func() {
		w.withPanel(func() {
			if g := w.maximizedGroup(); g != nil {
				w.group(g)
				return
			}
			w.node(w.layout)
		})
	})
}

func (w *Workspace) node(n *layout.Node) {
	if n.Group != nil {
		w.group(n.Group)
		return
	}
	firstNode, secondNode := n.First, n.Second
	first := func() { w.node(firstNode) }
	second := func() { w.node(secondNode) }
	w.nodeSplit(n, first, second).Style(style.Width(style.Fill), style.Height(style.Fill))
}
