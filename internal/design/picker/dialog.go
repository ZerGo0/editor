package picker

import (
	"github.com/ZerGo0/editor/internal/design/focus"
	"github.com/ZerGo0/editor/internal/design/token"
	s "github.com/egoist/mygo/style"
	"github.com/egoist/mygo/ui"
)

type Shortcut struct {
	Mods ui.Modifiers
	Key  ui.Key
	Run  func()
}

type DialogOptions struct {
	Layout     *ui.Signal[Layout]
	Shortcuts  []Shortcut
	WindowKeys focus.Keys
	OnClose    func()
}

var (
	backdropShape    = s.Of(s.Position(s.Absolute), s.Left(0), s.Top(0), s.Right(0), s.Bottom(0), s.Align(s.Center), s.Justify(s.Center))
	panelShape       = s.Of(s.Margin(token.GapControl.Px()), s.Width(s.Fill), s.Padding(token.PadPopover.Px()), s.Gap(token.PadPopover.Px()), s.Radius(token.RadiusPopover.Px()), s.BorderWidth(token.BorderWidth.Px()), s.ZIndex(token.LayerQuickInput.Z()))
	headerShape      = s.Of(s.Width(s.Fill), s.Align(s.Center), s.Gap(token.GapControl.Px()))
	headerLeftShape  = s.Of(s.Grow(1), s.MinWidth(0), s.Align(s.Center), s.Gap(token.GapTight.Px()))
	headerRightShape = s.Of(s.NoShrink(true), s.Align(s.Center), s.Gap(token.GapTight.Px()), s.Padding(0, token.PadInputEnd.Px()+token.BorderWidth.Px(), 0, 0))
)

func Dialog[L ui.StringValue](label L, o DialogOptions, body func()) {
	p := token.Of()
	closeDialog := func() {
		if o.OnClose != nil {
			o.OnClose()
		}
	}
	ui.Overlay(func() {
		back := ui.Column().Style(backdropShape).Modal()
		o.WindowKeys.Watch(back)
		win := back.Size()
		back.Children(func() {
			o.WindowKeys.Run()
			panel := ui.Column().Style(panelShape, s.Background(p.Layer.QuickInput), s.BorderColor(p.Border.Widget)).Role(ui.RoleDialog).Label(label)
			token.ElevationDialog.Apply(panel, p)
			if o.Layout != nil {
				place(panel, o.Layout, win)
			} else {
				panel.Style(s.MaxWidth(token.SearchPopupWidth.Px()), s.MaxHeight(func() s.Length {
					height := win.Get().Height
					if height <= 0 {
						return s.Fill
					}
					return s.Px(max(height-2*token.GapControl.Px(), 0))
				}))
			}
			panel.OnPressOutside(closeDialog)
			panel.Children(func() {
				body()
				if o.Layout != nil {
					sashes(o.Layout, win, panel)
				}
			})
		})
		for _, sc := range o.Shortcuts {
			back.OverlayShortcut(sc.Mods, sc.Key, sc.Run)
		}
		back.OverlayShortcut(0, ui.KeyEscape, closeDialog)
	})
	ui.Watch(ui.Current().WindowActive().Get, func(active, _ bool) {
		if !active {
			closeDialog()
		}
	})
}

func Header(left, right func()) ui.Element {
	return ui.Row().Style(headerShape).Role(ui.RoleNone).Children(func() {
		ui.Row().Style(headerLeftShape).Children(left)
		if right != nil {
			ui.Row().Style(headerRightShape).Children(right)
		}
	})
}
