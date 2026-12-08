package issueui

import (
	"reflect"
	"slices"
	"strconv"
	"strings"
	"time"

	"github.com/ZerGo0/editor/internal/design/action"
	"github.com/ZerGo0/editor/internal/design/badge"
	"github.com/ZerGo0/editor/internal/design/detail"
	"github.com/ZerGo0/editor/internal/design/feedback"
	"github.com/ZerGo0/editor/internal/design/field"
	"github.com/ZerGo0/editor/internal/design/token"
	"github.com/ZerGo0/editor/internal/ghshared"
	"github.com/ZerGo0/editor/internal/github"
	"github.com/ZerGo0/editor/internal/icons"
	s "github.com/egoist/mygo/style"
	"github.com/egoist/mygo/ui"
	"github.com/egoist/mygo/ui/markdown"
)

const editBodyLines = 8

type detailPhase int

const (
	detailClosed detailPhase = iota
	detailFailed
	detailLoading
	detailShown
)

type detailKey struct {
	phase detailPhase
	err   error
}

type headerKey struct {
	title   string
	number  int
	editing bool
}

type metaKey struct {
	state   string
	author  string
	created time.Time
}

type workKey struct {
	active bool
	prev   bool
	item   workItem
}

func (i *Issues) detailKey(d *issueData) detailKey {
	st := d.st.Get()
	switch {
	case i.Closed():
		return detailKey{phase: detailClosed}
	case st.err != nil && !st.loaded && st.issue.Number == 0:
		return detailKey{phase: detailFailed, err: st.err}
	case st.issue.Number == 0:
		return detailKey{phase: detailLoading}
	}
	return detailKey{phase: detailShown}
}

func (i *Issues) detailView(d *issueData) {
	ui.DynamicOn(func() detailKey { return i.detailKey(d) }, func(k detailKey) {
		if k.phase == detailClosed {
			return
		}
		detail.Page(func() {
			switch k.phase {
			case detailFailed:
				ghshared.DetailLoadFailed(d.number, k.err, func() { i.loadDetail(d) })
			case detailLoading:
				ghshared.DetailLoading(d.number)
			default:
				ui.Watch(func() bool { st := d.st.Get(); return st.stale && !st.loading }, func(reload, _ bool) {
					if reload {
						i.loadDetail(d)
					}
				})
				i.detailHeader(d)
				detail.Body("Issue", token.PageMaxWidth, func() { i.detailBody(d) })
			}
		})
	})
}

func (i *Issues) detailHeader(d *issueData) {
	ui.DynamicOn(func() headerKey {
		issue := d.st.Get().issue
		return headerKey{title: issue.Title, number: issue.Number, editing: d.editing.Get()}
	}, func(k headerKey) {
		o := detail.HeaderOptions{Title: k.title, Number: k.number, Busy: func() bool { return d.busy.Get() != "" || d.st.Get().loading }}
		if k.editing {
			o.Editor = func() {
				field.TextInput("Title", d.editTitle, field.InputOptions{AutoFocus: true, ID: "edit-title"})
			}
		}
		o.Actions = func() {
			ui.Show(func() bool { return d.st.Get().loading }, func() { feedback.Spinner("Refreshing") })
			action.IconButton(icons.Refresh, "Refresh", action.IconOptions{ID: "refresh"}).OnClick(func() { i.loadDetail(d) })
		}
		o.Meta = func() { i.detailMeta(d) }
		o.Toolbar = func() { i.detailActions(d, k.editing) }
		detail.Header(o)
	})
}

func (i *Issues) detailMeta(d *issueData) {
	ui.DynamicOn(func() metaKey {
		issue := d.st.Get().issue
		return metaKey{state: issue.State, author: issue.Author, created: issue.Created}
	}, func(k metaKey) {
		stateTag(github.Issue{State: k.state})
		author := k.author
		if author == "" {
			author = "unknown"
		}
		badge.Avatar(author, token.AvatarSize)
		ghshared.MutedText(author + " opened this " + ghshared.RelativeTime(i.env.Now(), k.created)).Style(s.Shrink(0))
	})
}

func (i *Issues) detailActions(d *issueData, editing bool) {
	busy := func() bool { return d.busy.Get() != "" }
	if editing {
		primaryButton("Save", busy).OnClick(func() { i.saveEdit(d) })
		ghshared.SmallButton("Cancel", busy).OnClick(func() { d.editing.Set(false) })
		ui.DynamicOn(d.editErr.Get, func(problem string) {
			if problem != "" {
				feedback.Notice(feedback.NoticeOptions{Tone: token.ToneError, Text: problem})
			}
		})
	} else {
		ghshared.SmallButton("Edit", busy).OnClick(func() { i.startEdit(d) })
		ui.DynamicOn(func() bool { return isOpen(d.st.Get().issue) }, func(open bool) {
			label := "Close Issue"
			if !open {
				label = "Reopen Issue"
			}
			ghshared.SmallButton(label, busy).OnClick(func() { i.toggleState(d) })
		})
	}
	i.workingButton(d)
	ghshared.SmallButton("Open on GitHub", func() bool { return d.st.Get().issue.URL == "" }).OnClick(func() { openExternal(d.st.Peek().issue.URL) })
	ui.DynamicOn(d.busy.Get, func(status string) {
		if status != "" {
			feedback.Spinner(status)
			ghshared.MutedText(status + "...")
		}
	})
}

func (i *Issues) workingButton(d *issueData) {
	busy := func() bool { return i.working.busy.Get() != "" }
	ui.DynamicOn(func() workKey {
		w := i.work.Get()
		if w.Active != nil && w.Active.Number == d.number {
			return workKey{active: true}
		}
		item, ok := w.previous(d.number)
		return workKey{prev: ok, item: item}
	}, func(k workKey) {
		switch {
		case k.active:
			ghshared.SmallButton("Stop Working", busy).OnClick(i.stopWorking)
		case k.prev:
			ghshared.SmallButton("Continue Working", busy).OnClick(func() { i.continueWorking(k.item) })
		default:
			primaryButton("Start Working", busy).OnClick(func() {
				issue := d.st.Peek().issue
				i.startWorking(d.number, &issue)
			})
		}
	})
}

type descriptionKey struct {
	editing bool
	body    string
}

func (i *Issues) detailBody(d *issueData) {
	ui.DynamicOn(func() string { return d.st.Get().partErr }, func(partErr string) {
		if partErr != "" {
			feedback.Notice(feedback.NoticeOptions{Tone: token.ToneWarning, Text: "Some details could not be loaded: " + partErr, Action: ghshared.RetryLabel, OnAction: func() { i.loadDetail(d) }})
		}
	})
	issue := ui.NewMemoFunc(func() github.Issue { return d.st.Get().issue }, func(a, b github.Issue) bool { return reflect.DeepEqual(a, b) })
	i.peopleCard(issue)
	detail.Card("Description", detail.CardOptions{}, func() {
		ui.DynamicOn(func() descriptionKey {
			if d.editing.Get() {
				return descriptionKey{editing: true}
			}
			return descriptionKey{body: issue.Get().Body}
		}, func(k descriptionKey) {
			switch {
			case k.editing:
				field.TextArea("Description", d.editBody, field.AreaOptions{Placeholder: "Describe the issue (Markdown is supported)", MinLines: editBodyLines, ID: "edit-body"})
			case strings.TrimSpace(k.body) == "":
				ghshared.MutedText("No description provided.")
			default:
				markdown.View(k.body, &d.md)
			}
		})
	})
	i.linkedCard(issue)
	i.timelineCard(d)
	ghshared.CommentBox(d.draft, d.busy.Get, func() { i.postComment(d) })
}

func (i *Issues) peopleCard(current *ui.Memo[github.Issue]) {
	ui.Dynamic(func() {
		issue := current.Get()
		detail.Card("Details", detail.CardOptions{}, func() {
			detail.Property("Assignees", func() {
				if len(issue.Assignees) == 0 {
					ghshared.MutedText("Nobody")
				}
				for _, name := range issue.Assignees {
					badge.Avatar(name, token.AvatarSize)
					mutedTag(name)
				}
			}, nil)
			detail.Property("Labels", func() {
				if len(issue.Labels) == 0 {
					ghshared.MutedText("None")
				}
				for _, l := range issue.Labels {
					labelTag(l)
				}
			}, nil)
			detail.Property("Milestone", func() {
				if issue.Milestone == nil {
					ghshared.MutedText("None")
					return
				}
				mutedTag(issue.Milestone.Title)
			}, nil)
		})
	})
}

func (i *Issues) linkedCard(current *ui.Memo[github.Issue]) {
	ui.Dynamic(func() {
		prs := current.Get().LinkedPRs
		if len(prs) == 0 {
			return
		}
		p := token.Of()
		detail.Card("Linked pull requests", detail.CardOptions{Count: len(prs)}, func() {
			for n, pr := range prs {
				ui.Row().Key(n).Style(s.Width(s.Fill), s.Align(s.Center), s.Gap(token.GapControl.Px())).Children(func() {
					ui.Icon(icons.PullRequest).Style(s.Width(token.IconSize.Px()), s.Height(token.IconSize.Px()), s.TextColor(p.Icon), s.NoShrink(true)).AccessHidden(true)
					ui.Text("#"+strconv.Itoa(pr.Number)+" "+pr.Title).Style(s.FontSize(token.TextBody.Px()), s.TextColor(p.Text.Primary), s.SingleLine(true), s.Grow(1), s.MinWidth(0))
					mutedTag(pr.State)
					ghshared.GhostButton("Open", "open-pr-"+strconv.Itoa(pr.Number)).Label("Open pull request #" + strconv.Itoa(pr.Number)).Disabled(pr.URL == "").OnClick(func() { openExternal(pr.URL) })
				})
			}
		})
	})
}

func (i *Issues) timelineCard(d *issueData) {
	comments := ui.NewMemoFunc(func() []github.Comment { return d.st.Get().comments }, slices.Equal[[]github.Comment])
	ui.Dynamic(func() {
		list := comments.Get()
		detail.Card("Conversation", detail.CardOptions{Count: len(list)}, func() {
			if len(list) == 0 {
				ghshared.MutedText("No comments yet.")
				return
			}
			now := i.env.Now()
			for _, cm := range list {
				detail.Comment(detail.CommentOptions{Author: commentAuthor(cm), Verb: "commented", Time: ghshared.RelativeTime(now, cm.Created)}, func() {
					if strings.TrimSpace(cm.Body) != "" {
						markdown.View(cm.Body, &d.md)
					}
				})
			}
		})
	})
}

func commentAuthor(cm github.Comment) string {
	if cm.Author == "" {
		return "unknown"
	}
	return cm.Author
}
