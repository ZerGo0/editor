package workspace

import (
	"strconv"
	"strings"

	"github.com/ZerGo0/editor/internal/design"
	"github.com/ZerGo0/editor/internal/design/token"
	"github.com/ZerGo0/editor/internal/layout"
	"github.com/ZerGo0/editor/internal/settings"
	s "github.com/egoist/mygo/style"
	"github.com/egoist/mygo/ui"
)

const (
	mainLabel       = "Editor"
	maximizedMark   = "max"
	splitOpen       = "("
	splitClose      = ")"
	splitVertical   = "v"
	splitHorizontal = "h"
	splitSeparator  = ","
)

var appearances = map[string]design.Appearance{
	settings.ThemeLight:     design.AppearanceLight,
	settings.ThemeDark:      design.AppearanceDark,
	settings.ThemeHighLight: design.AppearanceLight,
	settings.ThemeHighDark:  design.AppearanceDark,
}

func ThemeSettings(st *settings.Store) design.Settings {
	theme := st.String(settings.ColorTheme)
	high := theme == settings.ThemeHighDark || theme == settings.ThemeHighLight
	return design.Settings{Appearance: appearances[theme], HighContrast: high, FollowHighContrast: st.Bool(settings.AutoDetectContrast), SystemAccent: true}
}

func (w *Workspace) themeSettings() design.Settings {
	w.config.Get()
	return ThemeSettings(w.env.Settings)
}

func (w *Workspace) view() {
	c := ui.Current()
	w.attachContext(c)
	ui.Watch(w.config.Get, func(int, int) { c.SetZoom(w.zoom()) })
	design.Root(w.themeSettings, w.window)
}

func (w *Workspace) window() {
	c := ui.Current()
	p := token.Of()
	w.codeTheme = p.CodeTheme()
	w.watchActivity()
	w.watchReconfigure()
	w.watchPanelClosed()
	c.Root().Style(s.Background(p.Layer.Editor)).DrawOver(func(*ui.Painter, ui.Rect) { w.frames.Painted() }).
		ObserveInput(func(ev ui.InputEvent) {
			w.frames.FrameStarted()
			w.observeInput(ev)
		})
	main := ui.Column().Style(s.Width(s.Fill), s.Height(s.Fill)).TabStop(false).FocusRing(false).Role(ui.RoleNone).
		ObserveInput(w.observeMainKey).OnKey(w.mainKey)
	w.keys.main = main
	if w.active.ActiveTab() == nil {
		main.AutoFocus()
	}
	ui.Watch(func() bool {
		w.trackLayout()
		return w.active.ActiveTab() == nil && !c.Root().FocusWithin() && !w.surfaceOpen()
	}, func(lost, _ bool) {
		if lost {
			main.Focus()
		}
	})
	main.Children(func() {
		w.titleBar()
		ui.Row().Style(s.Grow(1), s.Width(s.Fill), s.MinHeight(0), s.Align(s.Stretch)).Children(func() {
			w.sidebarSplit().Style(s.Grow(1), s.Height(s.Fill), s.MinWidth(0))
		})
		w.statusBar()
	})
	w.overlays()
	w.quickInputView()
	w.promptView()
	w.watchNotices()
	w.toastHost()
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
	p := token.Of()
	ui.Column().Style(s.Width(s.Fill), s.Height(s.Fill), s.MinWidth(0), s.Background(p.Layer.Editor)).Role(ui.RoleMain).Label(mainLabel).Children(func() {
		ui.Errored(w.viewFailed, func() { w.withPanel(w.editors) })
	})
}

func (w *Workspace) editors() {
	ui.DynamicOn(w.structure, func(string) {
		w.sashes.reset()
		if g := w.maximizedGroup(); g != nil {
			w.group(g)
			return
		}
		w.node(w.layout)
	})
}

func (w *Workspace) structure() string {
	w.trackLayout()
	var b strings.Builder
	if g := w.maximizedGroup(); g != nil {
		b.WriteString(maximizedMark)
		b.WriteString(strconv.Itoa(g.ID))
		return b.String()
	}
	writeStructure(&b, w.layout)
	return b.String()
}

func writeStructure(b *strings.Builder, n *layout.Node) {
	if n.Group != nil {
		b.WriteString(strconv.Itoa(n.Group.ID))
		return
	}
	b.WriteString(splitOpen)
	if n.Vertical {
		b.WriteString(splitVertical)
	} else {
		b.WriteString(splitHorizontal)
	}
	writeStructure(b, n.First)
	b.WriteString(splitSeparator)
	writeStructure(b, n.Second)
	b.WriteString(splitClose)
}

func (w *Workspace) node(n *layout.Node) {
	if n.Group != nil {
		w.group(n.Group)
		return
	}
	firstNode, secondNode := n.First, n.Second
	first := func() { w.node(firstNode) }
	second := func() { w.node(secondNode) }
	w.nodeSplit(n, first, second).Style(s.Width(s.Fill), s.Height(s.Fill))
}
