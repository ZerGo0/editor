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
	ui.Column().Style(s.Grow(1), s.Width(s.Fill), s.Align(s.Center), s.Justify(s.Center), s.Gap(token.GapSection.Px())).Role(ui.RoleRegion).Label(watermarkLabel).Children(func() {
		if logo := resources.Logo(); logo != nil {
			ui.Image(logo).Style(s.Width(token.WatermarkLogoSize.Px()), s.Height(token.WatermarkLogoSize.Px()), s.Opacity(token.OpacityDisabled.Value())).
				AccessHidden(true)
		}
		ui.Column().Style(s.Width(token.WatermarkWidth.Px()), s.Gap(token.GapStack.Px())).Children(func() {
			for _, h := range watermarkHints {
				keys := w.keyLabel(h.command)
				if keys == "" {
					continue
				}
				ui.Row().Style(s.Width(s.Fill), s.Gap(token.GapGroup.Px()), s.Align(s.Center)).Children(func() {
					design.Text(h.label, token.TextLabel).Style(s.Grow(1), s.Basis(0), s.TextAlign(s.End), s.SingleLine(true))
					ui.Row().Style(s.Grow(1), s.Basis(0)).Children(func() { badge.Keys(keys) })
				})
			}
		})
	})
}
