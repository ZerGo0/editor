package feedback

import (
	"slices"

	"github.com/ZerGo0/editor/internal/design/action"
	"github.com/ZerGo0/editor/internal/design/token"
	"github.com/ZerGo0/editor/internal/icons"
	s "github.com/egoist/mygo/style"
	"github.com/egoist/mygo/ui"
)

const closeToastLabel = "Clear Notification"

type toastData struct {
	busy        bool
	secondary   string
	onSecondary func()
}

type ToastHostOptions struct {
	Focus *ui.Signal[bool]
}

var toneWords = map[token.Tone]string{token.ToneError: "Error", token.ToneWarning: "Warning", token.ToneInfo: "Info", token.ToneSuccess: "Success"}

var (
	toastViewport = s.Of(s.Position(s.Absolute), s.Right(token.PadPanel.Px()), s.Bottom(token.StatusBarHeight.Px()+token.PadPanel.Px()),
		s.Align(s.End), s.Gap(token.GapStack.Px()))
	toastShape  = s.Of(s.Width(token.ToastWidth.Px()), s.Radius(token.RadiusCard.Px()), s.BorderWidth(token.BorderWidth.Px()), s.Overflow(s.Clip))
	toastHeader = s.Of(s.Width(s.Fill), s.Padding(token.PadNoticeY.Px(), token.PadInputY.Px(), token.PadNoticeY.Px(), token.PadNoticeX.Px()),
		s.Gap(token.GapControl.Px()), s.Align(s.Start))
	toastIcon     = s.Of(toneIconShape, s.Margin((token.IconButtonSize.Px()-token.IconSize.Px())/2, 0, 0, 0))
	toastBody     = s.Of(s.Grow(1), s.MinWidth(0), s.Margin((token.IconButtonSize.Px()-token.TextBody.LineHeight())/2, 0, 0, 0), s.Gap(token.GapTight.Px()))
	toastTitleRow = s.Of(s.Width(s.Fill), s.Gap(token.GapControl.Px()), s.Align(s.Center))
	toastTitle    = s.Of(token.TextBody.Attr(), s.Grow(1), s.MinWidth(0))
	toastActions  = s.Of(s.Justify(s.End), s.Width(s.Fill), s.Gap(token.GapControl.Px()), s.Margin(token.GapInline.Px(), 0, 0, 0))
	toastButton   = s.Of(s.Height(token.ControlHeightSmall.Px()), s.Padding(0, token.PadControlX.Px()), s.Radius(token.RadiusControl.Px()),
		s.Align(s.Center), s.Justify(s.Center), s.BorderWidth(token.BorderWidth.Px()))
	closeToastShape = s.Of(s.Width(token.IconButtonSize.Px()), s.Height(token.IconButtonSize.Px()), s.Radius(token.RadiusControl.Px()),
		s.Align(s.Center), s.Justify(s.Center), s.NoShrink(true))
)

func ToneOf(kind string) token.Tone {
	for _, t := range []token.Tone{token.ToneInfo, token.ToneSuccess, token.ToneWarning, token.ToneError} {
		if t.String() == kind {
			return t
		}
	}
	return token.ToneNeutral
}

func ToastHost(o ToastHostOptions) {
	p := token.Of()
	var targets []ui.Element
	ui.ToastViewportBase(func(v ui.Element) { v.Style(toastViewport) }, func(t ui.ToastParts) {
		target := toast(p, t)
		targets = append(targets, target)
		ui.OnCleanup(func() { targets = slices.DeleteFunc(targets, func(el ui.Element) bool { return el == target }) })
	})
	if o.Focus == nil {
		return
	}
	ui.Watch(o.Focus.Get, func(on, _ bool) {
		if !on {
			return
		}
		o.Focus.Set(false)
		if n := len(targets); n > 0 {
			targets[n-1].Focus()
		}
	})
}

func toast(p *token.Palette, t ui.ToastParts) ui.Element {
	data := toastExtras[toastKey{ui.Current(), t.ID}]
	tone := ToneOf(t.Type)
	var first ui.Element
	hasAction := false
	t.Root.Style(toastShape, s.Background(p.Layer.Widget), s.BorderColor(p.Border.Widget), token.ElevationDialog.Attr(p))
	if tone == token.ToneError {
		t.Root.Role(ui.RoleAlert)
	}
	ui.Column().Style(s.Width(s.Fill)).Children(func() {
		ui.Row().Style(toastHeader).Children(func() {
			icon := ui.Icon(ToneIcon(tone)).Style(toastIcon, s.TextColor(p.Tone(tone)))
			if word := toneWords[tone]; word != "" {
				icon.Role(ui.RoleImage).Label(word)
			} else {
				icon.AccessHidden(true)
			}
			ui.Column().Style(toastBody).Children(func() {
				inline := actionFitsTitleRow(t.Toast, data)
				if inline {
					ui.Row().Style(toastTitleRow).Children(func() {
						ui.Text(t.Title).Style(toastTitle, s.TextColor(p.Text.Primary))
						first, hasAction = toastAction(p, t), true
					})
				} else {
					ui.Text(t.Title).Style(token.TextBody.Attr(), s.TextColor(p.Text.Primary))
				}
				if t.Description != "" {
					ui.Text(t.Description).Style(token.TextLabel.Attr(), s.TextColor(p.Text.Secondary)).Selectable()
				}
				if (t.Action != "" || data.secondary != "") && !inline {
					ui.Row().Style(toastActions).Children(func() {
						if data.secondary != "" {
							first, hasAction = toastSecondary(p, t, data), true
						}
						if t.Action != "" {
							first, hasAction = toastAction(p, t), true
						}
					})
				}
			})
			closed := closeToast(p, t)
			if !hasAction {
				first = closed
			}
		})
		if data.busy {
			ProgressBar(t.Title)
		}
	})
	return first
}

func actionFitsTitleRow(t ui.Toast, data toastData) bool {
	if t.Action == "" || t.Description != "" || data.secondary != "" {
		return false
	}
	titleWidth := ui.ShapeText(t.Title, token.TextBody.Attr(), 0).Width
	actionWidth := ui.ShapeText(t.Action, token.TextBody.Attr(), 0).Width + 2*token.PadControlX.Px() + 2*token.BorderWidth.Px()
	room := token.ToastWidth.Px() - token.PadNoticeX.Px() - token.PadInputY.Px() - token.IconSize.Px() - token.IconButtonSize.Px() - 3*token.GapControl.Px()
	return titleWidth+actionWidth <= room
}

func toastAction(p *token.Palette, t ui.ToastParts) ui.Element {
	return styleToastButton(p, t.ActionButton(), t.Action)
}

func toastSecondary(p *token.Palette, t ui.ToastParts, data toastData) ui.Element {
	return styleToastButton(p, ui.ButtonBase(), data.secondary).OnClick(func() {
		if data.onSecondary != nil {
			data.onSecondary()
		}
		t.Dismiss()
	})
}

func styleToastButton(p *token.Palette, b ui.Element, label string) ui.Element {
	return b.Style(toastButton, s.Background(p.Control.Secondary), s.BorderColor(p.Control.ButtonBorder),
		s.Hover(s.Background(p.Control.SecondaryHover)), s.Pressed(s.Background(p.Control.SecondaryHover))).
		Label(label).FocusRingOffset(token.FocusRingOffsetOuter.Px()).Children(func() {
		token.TextBody.WholeText(label).Style(s.TextColor(p.Control.SecondaryText), s.SingleLine(true))
	})
}

func closeToast(p *token.Palette, t ui.ToastParts) ui.Element {
	b := t.CloseButton().Style(closeToastShape, s.Hover(s.Background(p.Control.Hover)), s.Pressed(s.Background(p.Control.Pressed))).
		Label(closeToastLabel)
	action.Tooltip(b, closeToastLabel)
	return b.Children(func() {
		ui.Icon(icons.Close).Style(iconShape, s.TextColor(p.Icon))
	})
}
