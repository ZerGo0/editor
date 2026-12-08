package workspace

import (
	"github.com/ZerGo0/editor/internal/design"
	"github.com/ZerGo0/editor/internal/design/badge"
	"github.com/ZerGo0/editor/internal/design/token"
	"github.com/ZerGo0/editor/resources"
	s "github.com/egoist/mygo/style"
	"github.com/egoist/mygo/ui"
)

const watermarkLabel = "No open files"

type watermarkHint struct {
	label, command string
}

var watermarkHints = []watermarkHint{
	{label: "Show All Commands", command: "workbench.action.showCommands"},
	{label: "Go to File", command: "workbench.action.quickOpen"},
	{label: "Search Everywhere", command: "workbench.action.searchEverywhere"},
	{label: "Find in Files", command: "workbench.action.findInFiles"},
	{label: "Open Settings", command: "workbench.action.openSettings"},
}

func (w *Workspace) watermark() {
	// TODO(mygo 1.0): .Gap(token.GapSection.Px()) became an attribute of a style made once, as the view runs once: if it changes, give the attribute a signal or a function reading signals, s.Gap(func() … {…}), or the style s.Dynamic(func() s.Attr {…})
	ui.Column().Style(s.Grow(1), s.Width(s.Fill), s.Align(s.Center), s.Justify(s.Center), s.Gap(token.GapSection.Px())).Role(ui.RoleRegion).Label(watermarkLabel).Children(func() {
		if logo := resources.Logo(); logo != nil {
			// TODO(mygo 1.0): .Size(token.WatermarkLogoSize.Px()) became an attribute of a style made once, as the view runs once: if it changes, give the attribute a signal or a function reading signals, s.Width(func() … {…}), s.Height(func() … {…}), or the style s.Dynamic(func() s.Attr {…})
			// TODO(mygo 1.0): .Opacity(token.OpacityDisabled.Value()) became an attribute of a style made once, as the view runs once: if it changes, give the attribute a signal or a function reading signals, s.Opacity(func() … {…}), or the style s.Dynamic(func() s.Attr {…})
			ui.Image(logo).Style(s.Width(token.WatermarkLogoSize.Px()), s.Height(token.WatermarkLogoSize.Px()), s.Opacity(token.OpacityDisabled.Value())).
				AccessHidden(true)
		}
		// TODO(mygo 1.0): .Width(token.WatermarkWidth.Px()) became an attribute of a style made once, as the view runs once: if it changes, give the attribute a signal or a function reading signals, s.Width(func() … {…}), or the style s.Dynamic(func() s.Attr {…})
		// TODO(mygo 1.0): .Gap(token.GapStack.Px()) became an attribute of a style made once, as the view runs once: if it changes, give the attribute a signal or a function reading signals, s.Gap(func() … {…}), or the style s.Dynamic(func() s.Attr {…})
		ui.Column().Style(s.Width(token.WatermarkWidth.Px()), s.Gap(token.GapStack.Px())).Children(func() {
			// TODO(mygo 1.0): this loop runs once, as the view is made: if it depends on state, use ui.Show, ui.For or ui.Dynamic
			for _, h := range watermarkHints {
				keys := w.keyLabel(h.command)
				if keys == "" {
					continue
				}
				// TODO(mygo 1.0): .Gap(token.GapGroup.Px()) became an attribute of a style made once, as the view runs once: if it changes, give the attribute a signal or a function reading signals, s.Gap(func() … {…}), or the style s.Dynamic(func() s.Attr {…})
				ui.Row().Style(s.Width(s.Fill), s.Gap(token.GapGroup.Px()), s.Align(s.Center)).Children(func() {
					design.Text(h.label, token.TextLabel).Grow(1).Basis(0).TextAlign(s.End).SingleLine()
					ui.Row().Style(s.Grow(1), s.Basis(0)).Children(func() { badge.Keys(keys) })
				})
			}
		})
	})
}
