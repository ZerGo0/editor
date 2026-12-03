package feedback

import (
	"time"

	"github.com/ZerGo0/editor/internal/design/action"
	"github.com/ZerGo0/editor/internal/design/token"
	"github.com/ZerGo0/editor/internal/icons"
	"github.com/egoist/mygo/ui"
)

const (
	dismissLabel        = "Dismiss"
	stickyTimeout       = -1
	infoToastTimeout    = 15 * time.Second
	warningToastTimeout = 18 * time.Second
	errorToastTimeout   = 20 * time.Second
)

type NoticeOptions struct {
	Tone      token.Tone
	Text      string
	Action    string
	OnAction  func()
	OnDismiss func()
}

func Notice(c *ui.Context, o NoticeOptions) ui.Element {
	p := token.Of(c)
	bg, border := noticeColors(p, o.Tone)
	role := ui.RoleStatus
	if o.Tone == token.ToneError {
		role = ui.RoleAlert
	}
	return ui.Row(c).FillWidth().Padding(token.PadNoticeY.Px(), token.PadNoticeX.Px()).Gap(token.GapControl.Px()).AlignItems(ui.Center).
		Radius(token.RadiusControl.Px()).Background(bg).Border(token.BorderWidth.Px(), border).Role(role).Label(o.Text).Children(func() {
		ui.Icon(c, ToneIcon(o.Tone)).Size(token.IconSize.Px(), token.IconSize.Px()).TextColor(p.Tone(o.Tone)).Shrink(0).AccessHidden(true)
		token.TextLabel.Apply(ui.Text(c, o.Text)).TextColor(p.Text.Primary).Wrap().Grow(1).MinWidth(0)
		if o.Action != "" && o.OnAction != nil {
			if action.Button(c, o.Action, action.ButtonOptions{Small: true}).Clicked() {
				o.OnAction()
			}
		}
		if o.OnDismiss != nil {
			if action.IconButton(c, icons.Close, dismissLabel, action.IconOptions{}).Clicked() {
				o.OnDismiss()
			}
		}
	})
}

func ToneIcon(t token.Tone) *ui.SVG {
	switch t {
	case token.ToneError:
		return icons.Error
	case token.ToneWarning:
		return icons.Warning
	case token.ToneSuccess:
		return icons.Check
	}
	return icons.Info
}

func noticeColors(p *token.Palette, t token.Tone) (bg, border ui.Color) {
	switch t {
	case token.ToneError:
		return p.Severity.ErrorBackground, p.Severity.ErrorBorder
	case token.ToneWarning:
		return p.Severity.WarningBackground, p.Severity.WarningBorder
	case token.ToneInfo:
		return p.Severity.InfoBackground, p.Severity.InfoBorder
	}
	return p.Layer.Widget, p.Border.Widget
}

type ToastOptions struct {
	Tone        token.Tone
	Title       string
	Message     string
	Action      string
	OnAction    func()
	Secondary   string
	OnSecondary func()
	ID          string
	Sticky      bool
	Busy        bool
	OnClose     func()
}

func Toast(c *ui.Context, o ToastOptions) string {
	t := ui.Toast{ID: o.ID, Title: o.Title, Description: o.Message, Type: o.Tone.String(), Action: o.Action, OnAction: o.OnAction, OnClose: o.OnClose,
		Timeout: toastTimeout(o.Tone)}
	if o.Sticky || o.Busy {
		t.Timeout = stickyTimeout
	}
	t.Data = toastData{busy: o.Busy, secondary: o.Secondary, onSecondary: o.OnSecondary}
	return c.AddToast(t)
}

func toastTimeout(t token.Tone) time.Duration {
	switch t {
	case token.ToneError:
		return errorToastTimeout
	case token.ToneWarning:
		return warningToastTimeout
	}
	return infoToastTimeout
}
