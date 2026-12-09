package prui

import (
	"fmt"
	"slices"
	"strconv"
	"time"

	"github.com/ZerGo0/editor/internal/applog"
	"github.com/ZerGo0/editor/internal/design"
	"github.com/ZerGo0/editor/internal/design/action"
	"github.com/ZerGo0/editor/internal/design/feedback"
	"github.com/ZerGo0/editor/internal/design/list"
	"github.com/ZerGo0/editor/internal/design/token"
	"github.com/ZerGo0/editor/internal/ghshared"
	"github.com/ZerGo0/editor/internal/icons"
	s "github.com/egoist/mygo/style"
	"github.com/egoist/mygo/ui"
)

type notifState struct {
	items     []Notification
	loaded    bool
	loading   bool
	err       error
	modified  string
	poll      time.Duration
	fetchedAt time.Time
	gen       int
}

func (ns *notifState) expire() {
	ns.fetchedAt = time.Time{}
}

func (p *PRs) updateNotifs(fn func(ns *notifState)) {
	ns := p.notifs.Peek()
	fn(&ns)
	p.notifs.Set(ns)
}

func (p *PRs) NotificationsTitle() string {
	return notificationsName
}

func (p *PRs) NotificationsBadge() int {
	if p.Closed() || !p.ready() {
		return 0
	}
	n := 0
	for _, item := range p.notifs.Get().items {
		if item.Unread {
			n++
		}
	}
	return n
}

func (p *PRs) loadNotifications() {
	var gen int
	var modified string
	p.updateNotifs(func(ns *notifState) {
		ns.gen++
		gen = ns.gen
		ns.loading = true
		if ns.loaded {
			modified = ns.modified
		}
	})
	be, repo := p.be, p.repo
	applog.Go(func() {
		page, err := be.Notifications(p.Ctx, repo, modified)
		p.Post(func() {
			if gen != p.notifs.Peek().gen {
				return
			}
			p.updateNotifs(func(ns *notifState) {
				ns.loading = false
				ns.fetchedAt = p.env.Now()
				if err != nil {
					ns.err = err
					return
				}
				ns.err, ns.loaded = nil, true
				ns.poll = page.Poll
				if page.Modified != "" {
					ns.modified = page.Modified
				}
				if !page.NotModified {
					ns.items = page.Items
				}
			})
			p.AuthFailure(err)
		})
	})
}

type notifPoll struct {
	loading   bool
	fetchedAt time.Time
	poll      time.Duration
}

func (p *PRs) notificationsPoll() {
	c := ui.Current()
	var cancel func()
	ui.OnCleanup(func() {
		if cancel != nil {
			cancel()
		}
	})
	ui.Watch(func() notifPoll {
		ns := p.notifs.Get()
		return notifPoll{loading: ns.loading, fetchedAt: ns.fetchedAt, poll: ns.poll}
	}, func(k, _ notifPoll) {
		if cancel != nil {
			cancel()
			cancel = nil
		}
		if k.loading {
			return
		}
		poll := k.poll
		if poll <= 0 {
			poll = minPollInterval
		}
		due := k.fetchedAt.Add(poll)
		now := p.env.Now()
		if k.fetchedAt.IsZero() || !now.Before(due) {
			p.loadNotifications()
			return
		}
		cancel = c.After(due.Sub(now), p.loadNotifications)
	})
}

func (p *PRs) markNotification(n Notification, done bool) {
	be := p.be
	id := n.ID
	applog.Go(func() {
		err := be.MarkNotification(p.Ctx, id, done)
		p.Post(func() {
			if err != nil {
				p.Host.ShowError("Cannot update the notification", err)
				return
			}
			p.updateNotifs(func(ns *notifState) {
				items := slices.Clone(ns.items)
				for i := range items {
					if items[i].ID != id {
						continue
					}
					if done {
						items = slices.Delete(items, i, i+1)
					} else {
						items[i].Unread = false
					}
					break
				}
				ns.items = items
			})
		})
	})
}

func (p *PRs) openNotification(n Notification) {
	p.openPR(n.Number, nil)
	if n.Unread {
		p.markNotification(n, false)
	}
}

func (p *PRs) NotificationsActions() {
	ui.Show(p.Ready, func() {
		action.IconButton(icons.Refresh, "Refresh Notifications", action.IconOptions{ID: "refresh-notifications"}).OnClick(func() {
			p.updateNotifs(func(ns *notifState) { ns.expire(); ns.modified = "" })
		})
	})
}

func (p *PRs) NotificationsLoading() bool {
	return p.Ready() && p.notifs.Get().loading
}

type notifViewKind int

const (
	notifViewClosed notifViewKind = iota
	notifViewState
	notifViewReady
)

type notifKind int

const (
	notifError notifKind = iota
	notifSkeleton
	notifEmpty
	notifList
)

type notifKey struct {
	kind notifKind
	err  error
}

func (p *PRs) NotificationsView() {
	ui.DynamicOn(func() notifViewKind {
		switch {
		case p.Closed():
			return notifViewClosed
		case !p.ready():
			return notifViewState
		}
		return notifViewReady
	}, func(k notifViewKind) {
		switch k {
		case notifViewState:
			p.stateView()
		case notifViewReady:
			p.notificationsBody()
		}
	})
}

func (p *PRs) notificationsBody() {
	p.notificationsPoll()
	ui.Column().Style(s.Grow(1), s.Width(s.Fill), s.MinHeight(0)).Children(func() {
		ui.DynamicOn(func() notifKey {
			ns := p.notifs.Get()
			switch {
			case ns.err != nil && len(ns.items) == 0:
				return notifKey{kind: notifError, err: ns.err}
			case !ns.loaded:
				return notifKey{kind: notifSkeleton}
			case len(ns.items) == 0:
				return notifKey{kind: notifEmpty}
			}
			return notifKey{kind: notifList}
		}, func(k notifKey) {
			switch k.kind {
			case notifError:
				ui.Column().Style(s.Width(s.Fill), s.Padding(token.GapInline.Px(), token.PadRow.Px())).Children(func() {
					ghshared.ErrorNotice(k.err, func() { p.updateNotifs((*notifState).expire) })
				})
			case notifSkeleton:
				list.Skeleton("Loading notifications", list.SkeletonRows, func(i int) list.Item {
					return p.notificationItem(Notification{Title: feedback.Placeholder(i, notificationWords+i%notificationWords), Number: i + 1, Updated: p.env.Now()})
				})
			case notifEmpty:
				feedback.Empty(feedback.EmptyOptions{Icon: icons.Check, Title: "You are all caught up", Message: "New pull request activity shows here."})
			default:
				list.View(func() []Notification { return p.notifs.Get().items }, func(n Notification) string { return n.ID },
					list.ViewOptions[Notification, string]{Label: "Notifications", RowLabel: notificationLabel, Select: p.notifSel}, p.notificationItem).OnActivate(p.openNotification)
			}
		})
	})
}

func notificationLabel(n Notification) string {
	return fmt.Sprintf("%s, #%d, %s", n.Title, n.Number, n.Reason)
}

const notificationWords = 3

func (p *PRs) notificationItem(n Notification) list.Item {
	pal := token.Of()
	reference := p.repo.Owner + "/" + p.repo.Name + " #" + strconv.Itoa(n.Number)
	description := reference
	if when := ghshared.RelativeTime(p.env.Now(), n.Updated); when != "" {
		description += prMetaSeparator + when
	}
	reason := reasonLabel(n.Reason)
	dotColor := s.Transparent
	if n.Unread {
		dotColor = pal.Accent.Base
	}
	return list.Item{
		Label:        n.Title,
		Strong:       n.Unread,
		Description:  description,
		Pills:        []list.Pill{{Text: reason, Icon: reasonIcon(n.Reason), Tone: token.ToneInfo, Tooltip: reason}},
		Tooltip:      n.Title + "\n" + reference + prMetaSeparator + reason,
		LeadingWidth: token.IconSizeSmall.Px() + token.GapRowIcon.Px() + token.IconSize.Px(),
		Leading: func() {
			design.Inline(token.GapRowIcon, func() {
				dot := ui.Icon(icons.Dot).Style(checkIconShape, s.TextColor(dotColor))
				if n.Unread {
					dot.Label("Unread")
				} else {
					dot.AccessHidden(true)
				}
				ui.Icon(icons.PullRequest).Style(prIconShape, s.TextColor(pal.Icon)).AccessHidden(true)
			})
		},
		OnClick: func() { p.openNotification(n) },
		Menu: func(m *ui.Menu) {
			action.Item(m, "Open Pull Request", action.ItemOptions{}).OnClick(func() { p.openNotification(n) })
			action.Item(m, "Open on GitHub", action.ItemOptions{}).OnClick(func() { openExternal(pullURL(p.repo, n.Number)) })
			m.Separator()
			action.Item(m, "Mark as Read", action.ItemOptions{Disabled: !n.Unread}).OnClick(func() { p.markNotification(n, false) })
			action.Item(m, "Mark as Done", action.ItemOptions{}).OnClick(func() { p.markNotification(n, true) })
		},
	}
}

func reasonIcon(reason string) *ui.SVG {
	switch reason {
	case "review_requested":
		return icons.Preview
	case "mention", "team_mention", "comment":
		return icons.Comment
	case "author":
		return icons.Edit
	case "ci_activity":
		return icons.Play
	case "state_change":
		return icons.Merge
	}
	return icons.Info
}

func reasonLabel(reason string) string {
	switch reason {
	case "review_requested":
		return "review requested"
	case "mention":
		return "mentioned"
	case "team_mention":
		return "team mentioned"
	case "author":
		return "your pull request"
	case "assign":
		return "assigned"
	case "ci_activity":
		return "CI activity"
	case "state_change":
		return "state changed"
	case "comment":
		return "new comment"
	}
	return reason
}
