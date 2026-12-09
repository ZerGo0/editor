package feedback

import (
	"strconv"
	"time"

	"github.com/ZerGo0/editor/internal/design/action"
	"github.com/ZerGo0/editor/internal/design/token"
	"github.com/ZerGo0/editor/internal/icons"
	s "github.com/egoist/mygo/style"
	"github.com/egoist/mygo/ui"
)

const (
	dismissLabel        = "Dismiss"
	stickyTimeout       = -1
	infoToastTimeout    = 15 * time.Second
	warningToastTimeout = 18 * time.Second
	errorToastTimeout   = 20 * time.Second
	toastIDPrefix       = "feedback-toast-"
)

var (
	noticeShape = s.Of(s.Width(s.Fill), s.Padding(token.PadNoticeY.Px(), token.PadNoticeX.Px()), s.Gap(token.GapControl.Px()), s.Align(s.Center),
		s.Radius(token.RadiusControl.Px()), s.BorderWidth(token.BorderWidth.Px()))
	toneIconShape = s.Of(iconShape, s.NoShrink(true))
	noticeText    = s.Of(token.TextLabel.Attr(), s.Grow(1), s.Basis(s.MaxContent), s.MinWidth(0))
	noticeBody    = s.Of(s.Grow(1), s.MinWidth(0), s.Wrap(true), s.Gap(token.GapControl.Px()), s.Align(s.Center))
)

type NoticeOptions struct {
	Tone      token.Tone
	Text      string
	Action    string
	OnAction  func()
	OnDismiss func()
}

func Notice(o NoticeOptions) ui.Element {
	p := token.Of()
	bg, border := noticeColors(p, o.Tone)
	role := ui.RoleStatus
	if o.Tone == token.ToneError {
		role = ui.RoleAlert
	}
	return ui.Row().Style(noticeShape, s.Background(bg), s.BorderColor(border)).Role(role).Label(o.Text).Children(func() {
		ui.Icon(ToneIcon(o.Tone)).Style(toneIconShape, s.TextColor(p.Tone(o.Tone))).AccessHidden(true)
		ui.Row().Style(noticeBody).Children(func() {
			ui.Text(o.Text).Style(noticeText, s.TextColor(p.Text.Primary))
			if o.Action != "" && o.OnAction != nil {
				action.Button(o.Action, action.ButtonOptions{Small: true}).OnClick(o.OnAction)
			}
		})
		if o.OnDismiss != nil {
			action.IconButton(icons.Close, dismissLabel, action.IconOptions{}).OnClick(o.OnDismiss)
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

func noticeColors(p *token.Palette, t token.Tone) (bg, border s.Color) {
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

type toastKey struct {
	c  *ui.Context
	id string
}

var (
	toastExtras = map[toastKey]toastData{}
	toastsMade  int
)

func Toast(o ToastOptions) string {
	c := ui.Current()
	t := ui.Toast{ID: o.ID, Title: o.Title, Description: o.Message, Type: o.Tone.String(), Action: o.Action, OnAction: o.OnAction,
		Timeout: toastTimeout(o.Tone)}
	if o.Sticky || o.Busy {
		t.Timeout = stickyTimeout
	}
	if t.ID == "" {
		toastsMade++
		t.ID = toastIDPrefix + strconv.Itoa(toastsMade)
	}
	key := toastKey{c, t.ID}
	toastExtras[key] = toastData{busy: o.Busy, secondary: o.Secondary, onSecondary: o.OnSecondary}
	t.OnClose = func() {
		delete(toastExtras, key)
		if o.OnClose != nil {
			o.OnClose()
		}
	}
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
