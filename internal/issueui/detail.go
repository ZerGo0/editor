package issueui

import (
	"context"
	"fmt"
	"net/url"
	"strings"
	"sync"

	"github.com/ZerGo0/editor/internal/applog"
	"github.com/ZerGo0/editor/internal/design/detail"
	"github.com/ZerGo0/editor/internal/ghshared"
	"github.com/ZerGo0/editor/internal/github"
	"github.com/egoist/mygo/ui"
	"github.com/egoist/mygo/ui/markdown"
	"github.com/egoist/mygo/ui/markdown/parser"
)

type issueData struct {
	number      int
	gen         int
	openedTitle string
	md          markdown.Options
	st          *ui.Signal[detailState]
	busy        *ui.Signal[string]
	draft       *ui.Signal[string]
	editing     *ui.Signal[bool]
	editTitle   *ui.Signal[string]
	editBody    *ui.Signal[string]
	editErr     *ui.Signal[string]
}

type detailState struct {
	issue    github.Issue
	comments []github.Comment
	loaded   bool
	loading  bool
	stale    bool
	err      error
	partErr  string
}

func newIssueData(number int) *issueData {
	return &issueData{
		number:    number,
		st:        ui.NewSignalFunc(detailState{}, nil),
		busy:      ui.NewSignal(""),
		draft:     ui.NewSignal(""),
		editing:   ui.NewSignal(false),
		editTitle: ui.NewSignal(""),
		editBody:  ui.NewSignal(""),
		editErr:   ui.NewSignal(""),
	}
}

func (d *issueData) update(fn func(st *detailState)) {
	st := d.st.Peek()
	fn(&st)
	d.st.Set(st)
}

func (i *Issues) dataFor(number int) *issueData {
	d := i.details[number]
	if d == nil {
		d = newIssueData(number)
		d.md.Theme = detail.MarkdownTheme()
		d.md.Resolve = i.resolveReference
		d.md.OnLink = i.openLink
		i.details[number] = d
	}
	return d
}

func (i *Issues) resolveReference(in parser.Inline) (string, bool) {
	switch in.Kind {
	case parser.Mention:
		login := in.Login()
		if login == "" || strings.Contains(login, "/") {
			return "", false
		}
		return userURL(i.repo, login), true
	case parser.Reference:
		repo, number := in.Ref()
		if number <= 0 {
			return "", false
		}
		if repo == "" {
			return issueURL(i.repo, number), true
		}
		owner, name, ok := strings.Cut(repo, "/")
		if !ok || owner == "" || name == "" {
			return "", false
		}
		return issueURL(github.Remote{Host: i.repo.Host, Owner: owner, Name: name}, number), true
	}
	return "", false
}

func safeURL(raw string) bool {
	u, err := url.Parse(raw)
	return err == nil && (u.Scheme == "https" || u.Scheme == "http") && u.Host != ""
}

func (i *Issues) openLink(raw string) {
	if !safeURL(raw) {
		return
	}
	if err := i.env.OpenURL(raw); err != nil {
		i.Host.ShowError("Cannot open the link", err)
	}
}

func openExternal(raw string) {
	c := ui.Current()
	if safeURL(raw) {
		c.OpenURL(raw)
	}
}

type detailResult struct {
	issue    github.Issue
	comments []github.Comment
	partErr  string
	err      error
}

func fetchDetail(ctx context.Context, be Backend, repo github.Remote, number int) detailResult {
	var res detailResult
	var commentErr error
	var wg sync.WaitGroup
	wg.Add(1)
	applog.Go(func() {
		defer wg.Done()
		res.comments, commentErr = be.IssueComments(ctx, repo, number)
	})
	res.issue, res.err = be.GetIssue(ctx, repo, number)
	wg.Wait()
	if res.err == nil && commentErr != nil {
		res.partErr = "comments: " + ghshared.ErrorText(commentErr)
	}
	return res
}

func (i *Issues) showRestored(number int) {
	d := i.dataFor(number)
	if st := d.st.Peek(); !st.loaded && !st.loading && st.err == nil {
		i.loadDetail(d)
	}
	i.detailView(d)
}

func (i *Issues) loadDetail(d *issueData) {
	d.update(func(st *detailState) { st.loading, st.stale = true, false })
	be, repo, number := i.be, i.repo, d.number
	ghshared.Latest(&i.Session, &d.gen, func(ctx context.Context) detailResult {
		return fetchDetail(ctx, be, repo, number)
	}, func(res detailResult) { i.applyDetail(d, res) })
}

func (i *Issues) applyDetail(d *issueData, res detailResult) {
	d.update(func(st *detailState) {
		st.loading = false
		if res.err != nil {
			st.err = res.err
			return
		}
		st.err, st.partErr = nil, res.partErr
		st.loaded = true
		st.issue = res.issue
		if res.partErr == "" {
			st.comments = res.comments
		}
	})
	if res.err != nil {
		i.AuthFailure(res.err)
		return
	}
	i.retitle(d)
}

func (i *Issues) retitle(d *issueData) {
	title := d.st.Peek().issue.Title
	if d.openedTitle == title {
		return
	}
	d.openedTitle = title
	i.Host.OpenView(detailID(i.repo, d.number), detailTitle(d.number, title), func() { i.detailView(d) })
}

func (i *Issues) openIssue(number int, preload *github.Issue) {
	if !i.requireReady() {
		return
	}
	d := i.dataFor(number)
	if preload != nil && !d.st.Peek().loaded {
		d.update(func(st *detailState) { st.issue = *preload })
	}
	if st := d.st.Peek(); !st.loaded && !st.loading {
		i.loadDetail(d)
	}
	title := d.st.Peek().issue.Title
	d.openedTitle = title
	i.Host.OpenView(detailID(i.repo, number), detailTitle(number, title), func() { i.detailView(d) })
}

func (i *Issues) postComment(d *issueData) {
	be, repo, number := i.be, i.repo, d.number
	i.PostComment(d.busy, d.draft.Peek(), func(ctx context.Context, body string) (github.Comment, error) {
		return be.AddIssueComment(ctx, repo, number, body)
	}, func(comment github.Comment) {
		d.update(func(st *detailState) {
			st.comments = append(st.comments, comment)
			st.issue.Comments++
		})
		d.draft.Set("")
	})
}

func (i *Issues) editIssue(d *issueData, edit github.IssueEdit, status, failure string, done func()) {
	be, repo, number := i.be, i.repo, d.number
	i.Act(d.busy, status, failure, func(ctx context.Context) (func(), error) {
		updated, err := be.EditIssue(ctx, repo, number, edit)
		if err != nil {
			return nil, err
		}
		return func() {
			d.update(func(st *detailState) {
				updated.LinkedPRs = st.issue.LinkedPRs
				st.issue = updated
			})
			i.markListsStale()
			i.retitle(d)
			if done != nil {
				done()
			}
		}, nil
	})
}

func (i *Issues) markListsStale() {
	for _, s := range ui.Untrack(i.side.Peek().all) {
		s.Update(func(d *sectionData) { d.Stale = true })
	}
}

func (i *Issues) toggleState(d *issueData) {
	next, notice := github.StateClosed, "Closed"
	if !isOpen(d.st.Peek().issue) {
		next, notice = github.StateOpen, "Reopened"
	}
	number := d.number
	i.editIssue(d, github.IssueEdit{State: &next}, notice+" issue", "Cannot change the issue state", func() {
		i.Host.Notify(fmt.Sprintf("%s #%d", notice, number))
	})
}

func (i *Issues) startEdit(d *issueData) {
	issue := d.st.Peek().issue
	d.editErr.Set("")
	d.editTitle.Set(issue.Title)
	d.editBody.Set(issue.Body)
	d.editing.Set(true)
}

func (i *Issues) saveEdit(d *issueData) {
	issue := d.st.Peek().issue
	title := trimmed(d.editTitle.Peek())
	if title == "" {
		d.editErr.Set("Enter a title.")
		return
	}
	var edit github.IssueEdit
	if title != issue.Title {
		edit.Title = &title
	}
	if body := d.editBody.Peek(); body != issue.Body {
		edit.Body = &body
	}
	if edit.Title == nil && edit.Body == nil {
		d.editing.Set(false)
		return
	}
	i.editIssue(d, edit, "Saving issue", "Cannot save the issue", func() { d.editing.Set(false) })
}
