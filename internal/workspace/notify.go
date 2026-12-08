package workspace

import (
	"log"

	"github.com/ZerGo0/editor/internal/design"
	"github.com/ZerGo0/editor/internal/design/action"
	"github.com/ZerGo0/editor/internal/design/badge"
	"github.com/ZerGo0/editor/internal/design/chrome"
	"github.com/ZerGo0/editor/internal/design/feedback"
	"github.com/ZerGo0/editor/internal/design/pane"
	"github.com/ZerGo0/editor/internal/design/token"
	"github.com/ZerGo0/editor/internal/errtext"
	"github.com/ZerGo0/editor/internal/icons"
	"github.com/ZerGo0/editor/internal/plural"
	"github.com/ZerGo0/editor/internal/workspace/notices"
	s "github.com/egoist/mygo/style"
	"github.com/egoist/mygo/ui"
)

const (
	notificationsTitle  = "Notifications"
	noNotifications     = "No new notifications"
	clearNotifications  = "Clear All Notifications"
	hideNotifications   = "Hide Notifications"
	closeNotification   = "Clear Notification"
	doNotDisturbLabel   = "Toggle Do Not Disturb Mode"
	doNotDisturbTooltip = "Do Not Disturb: show only error notifications as pop-ups"
	showNotificationsID = "notifications.showList"
	cancelActionLabel   = "Cancel"
)

type toastState struct {
	shown        map[string]bool
	hide         bool
	focus        *ui.Signal[bool]
	doNotDisturb *ui.Signal[bool]
}

type noteView struct {
	rev    int
	center bool
}

type noteStatus struct {
	unread int
	dnd    bool
}

func (w *Workspace) noteChanged() {
	w.update(func() { w.noteRev.Update(func(n int) int { return n + 1 }) })
}

func (w *Workspace) notify(n notices.Notice) string {
	id := w.notes.Add(n)
	if w.win == nil {
		log.Printf("%s: %s", n.Title, n.Detail)
	}
	w.noteChanged()
	return id
}

func (w *Workspace) closeNotice(id string) {
	w.notes.Close(id)
	w.noteChanged()
}

func (w *Workspace) setNotice(text string) {
	w.notify(notices.Notice{Tone: token.ToneInfo, Title: text})
}

func (w *Workspace) NotifyAction(title, detail, label string, onAction func()) {
	w.notify(notices.Notice{Tone: token.ToneInfo, Title: title, Detail: detail, Actions: []notices.Action{{Label: label, Run: onAction}}})
}

func (w *Workspace) showError(title string, err error, actions ...notices.Action) {
	log.Printf("%s: %v", title, err)
	w.notify(notices.Notice{Tone: token.ToneError, Title: title, Detail: errtext.Text(err), Raw: err.Error(), Actions: actions})
}

func (w *Workspace) Warn(title, detail string, actions ...notices.Action) {
	w.notify(notices.Notice{Tone: token.ToneWarning, Title: title, Detail: detail, Actions: actions})
}

func (w *Workspace) busyNotice(title string, cancel func()) string {
	return w.notify(notices.Notice{Tone: token.ToneInfo, Title: title, Busy: true, Actions: []notices.Action{{Label: cancelActionLabel, Run: cancel}}})
}

func (w *Workspace) progress(title string, cancel func()) func() {
	id := w.busyNotice(title, cancel)
	return func() { w.closeNotice(id) }
}

func (w *Workspace) watchNotices() {
	c := ui.Current()
	t := &w.toasts
	ui.Watch(func() noteView { return noteView{rev: w.noteRev.Get(), center: w.noteCenter.Get()} }, func(v, _ noteView) {
		show, closed := w.notes.Take()
		for _, id := range closed {
			c.CloseToast(id)
		}
		if (v.center || t.hide) && len(t.shown) > 0 {
			c.CloseToast("")
		}
		t.hide = false
		if v.center {
			return
		}
		if t.shown == nil {
			t.shown = map[string]bool{}
		}
		for _, n := range show {
			if t.doNotDisturb.Peek() && n.Tone != token.ToneError {
				continue
			}
			o := feedback.ToastOptions{ID: n.ID, Tone: n.Tone, Title: n.Title, Message: n.Detail, Sticky: n.StaysOpen(), Busy: n.Busy,
				OnClose: func() { delete(t.shown, n.ID) }}
			if len(n.Actions) > 0 {
				o.Action, o.OnAction = n.Actions[0].Label, n.Actions[0].Run
			}
			if len(n.Actions) > 1 {
				o.Secondary, o.OnSecondary = n.Actions[1].Label, n.Actions[1].Run
			}
			t.shown[feedback.Toast(o)] = true
		}
	})
}

func (w *Workspace) toastHost() {
	feedback.ToastHost(feedback.ToastHostOptions{Focus: w.toasts.focus})
}

func (w *Workspace) toastsVisible() bool {
	return len(w.toasts.shown) > 0 && !w.noteCenter.Peek()
}

func (w *Workspace) HideToasts() {
	w.toasts.hide = true
	w.noteChanged()
}

func (w *Workspace) FocusToasts() {
	w.toasts.focus.Set(w.toastsVisible())
}

func (w *Workspace) ToggleDoNotDisturb() {
	w.toasts.doNotDisturb.Update(func(on bool) bool { return !on })
	if w.toasts.doNotDisturb.Peek() {
		w.HideToasts()
	}
}

func (w *Workspace) ToggleNotifications() {
	w.noteCenter.Update(func(open bool) bool { return !open })
	if w.noteCenter.Peek() {
		w.notes.MarkRead()
	}
	w.noteChanged()
}

func (w *Workspace) HideNotifications() {
	w.noteCenter.Set(false)
}

func (w *Workspace) ClearNotifications() {
	w.notes.Clear()
	w.noteChanged()
}

func (w *Workspace) noteStatusOf() noteStatus {
	w.noteRev.Get()
	st := noteStatus{dnd: w.toasts.doNotDisturb.Get()}
	if !w.noteCenter.Get() {
		st.unread = w.notes.Unread()
	}
	return st
}

func (w *Workspace) notificationsStatus() {
	c := ui.Current()
	anchor := ui.Row().Style(s.Height(s.Fill), s.Align(s.Center))
	anchor.Children(func() {
		ui.DynamicOn(w.noteStatusOf, func(st noteStatus) {
			text, label := "", notificationsTitle
			if st.unread > 0 {
				text, label = badge.CountText(st.unread), plural.Count(st.unread, "New Notification", "New Notifications")
			}
			icon := icons.Bell
			if st.dnd {
				icon = icons.BellOff
			}
			chrome.StatusItem(text, chrome.StatusOptions{Icon: icon, ID: "notifications", Command: showNotificationsID, Label: label, Tooltip: notificationsTitle})
		})
	})
	ui.Popover(anchor, w.noteCenter, w.notificationCenter)
	active := c.WindowActive()
	ui.Watch(func() bool { return w.noteCenter.Get() && !active.Get() }, func(close, _ bool) {
		if close {
			w.noteCenter.Set(false)
		}
	})
}

func (w *Workspace) notificationCenter(panel ui.Element) {
	c := ui.Current()
	p := token.Of()
	panel.Style(s.Width(token.NotificationsWidth.Px())).Role(ui.RoleDialog).Label(notificationsTitle).ObserveInput(func(ev ui.InputEvent) {
		if ev.Kind == ui.InputKeyDown && ev.Key == ui.KeyEscape {
			c.Post(w.HideNotifications)
		}
	})
	pane.ViewTitle(notificationsTitle, pane.TitleOptions{ShowActions: true, Actions: func() {
		clearAll := action.IconButton(icons.ClearAll, clearNotifications, action.IconOptions{Disabled: func() bool {
			w.noteRev.Get()
			return len(w.notes.List()) == 0
		}}).OnClick(w.ClearNotifications)
		action.ToggleIconButton(icons.BellOff, doNotDisturbLabel, w.toasts.doNotDisturb, action.IconOptions{Tooltip: doNotDisturbTooltip})
		hide := action.IconButton(icons.ChevronDown, hideNotifications, action.IconOptions{}).OnClick(w.HideNotifications)
		if len(w.notes.List()) > 0 {
			clearAll.AutoFocus()
		} else {
			hide.AutoFocus()
		}
	}})
	ui.DynamicOn(w.noteRev.Get, func(int) {
		list := w.notes.List()
		if len(list) == 0 {
			design.Text(noNotifications, token.TextLabel).Style(s.Padding(token.PadInputY.Px(), token.PadView.Px(), token.PadPanel.Px(), token.PadView.Px()))
			return
		}
		ui.ScrollView().Style(s.Width(s.Fill), s.MaxHeight(token.NotificationsMax.Px())).Children(func() {
			for _, n := range list {
				w.noticeRow(p, n)
			}
		})
	})
}

func (w *Workspace) noticeRow(p *token.Palette, n notices.Notice) {
	ui.Row().Key(n.ID).Style(s.Width(s.Fill), s.Padding(token.PadNoticeY.Px(), token.PadInputY.Px(), token.PadNoticeY.Px(), token.PadView.Px()), s.Gap(token.GapControl.Px()), s.Align(s.Start), s.BorderColor(p.Border.Section), s.BorderWidth(token.BorderWidth.Px(), 0, 0, 0)).
		Children(func() {
			ui.Icon(feedback.ToneIcon(n.Tone)).Style(s.Width(token.IconSize.Px()), s.Height(token.IconSize.Px()), s.TextColor(p.Tone(n.Tone)), s.NoShrink(true)).AccessHidden(true)
			ui.Column().Style(s.Grow(1), s.MinWidth(0), s.Gap(token.GapTight.Px())).Children(func() {
				design.Text(n.Title, token.TextBody).Style(s.Wrap(true))
				if n.Detail != "" {
					design.Text(n.Detail, token.TextLabel).Style(s.Wrap(true)).Selectable()
				}
				if n.Raw != "" && n.Raw != n.Detail {
					design.Text(n.Raw, token.TextCaption).Style(s.Wrap(true)).Selectable()
				}
				if n.Busy {
					feedback.ProgressBar(n.Title)
				}
				if len(n.Actions) == 0 {
					return
				}
				design.Inline(token.GapControl, func() {
					for _, a := range n.Actions {
						action.Button(a.Label, action.ButtonOptions{Variant: action.Secondary, Small: true}).OnClick(func() {
							w.closeNotice(n.ID)
							a.Run()
						})
					}
				})
			})
			action.IconButton(icons.Close, closeNotification, action.IconOptions{ID: "close-" + n.ID}).OnClick(func() { w.closeNotice(n.ID) })
		})
}
