package prui

import (
	"context"
	"fmt"
	"maps"
	"slices"
	"sync"
	"time"

	"github.com/ZerGo0/editor/internal/applog"
	"github.com/ZerGo0/editor/internal/design/detail"
	"github.com/ZerGo0/editor/internal/ghshared"
	"github.com/ZerGo0/editor/internal/github"
	"github.com/egoist/mygo/ui"
	"github.com/egoist/mygo/ui/markdown"
)

const (
	checkNameFmt        = "%s: %s"
	mergeSubjectFmt     = "%s (#%d)"
	deleteBranchLabel   = "Delete branch after merge"
	resolveAfterLabel   = "Resolve thread after replying"
	confirmMergeAction  = "Merge"
	headRepoMissingNote = "The head repository is not available."
)

var mergeChoices = []mergeChoice{
	{"Create a merge commit", github.MergeMethodMerge},
	{"Squash and merge", github.MergeMethodSquash},
	{"Rebase and merge", github.MergeMethodRebase},
}

type checkRow struct {
	github.Check
	Required bool
	JobID    int64
	RunID    int64
}

func enrichChecks(checks []github.Check, runs []CheckRun) []checkRow {
	byName := make(map[string]CheckRun, len(runs))
	for _, r := range runs {
		byName[r.Name] = r
	}
	rows := make([]checkRow, 0, len(checks))
	for _, c := range checks {
		row := checkRow{Check: c}
		if r, ok := byName[c.Name]; ok {
			row.Required, row.JobID, row.RunID = r.Required, r.JobID, r.RunID
		}
		rows = append(rows, row)
	}
	return rows
}

type prData struct {
	number        int
	ver           *ui.Signal[int]
	pr            github.PullRequest
	loaded        bool
	loading       bool
	stale         bool
	gen           int
	err           error
	partErrs      []string
	files         []github.PRFile
	checks        []checkRow
	timeline      []TimelineEvent
	reviews       []github.Review
	threads       []github.Thread
	commits       []github.Commit
	viewed        map[string]bool
	ov            Overview
	hasOv         bool
	since         []github.PRFile
	sinceSHA      string
	pendingReview string
	baseSHA       string
	openedTitle   string
	loadedAt      time.Time
	md            markdown.Options
	busy          *ui.Signal[string]
	draft         *ui.Signal[string]
	titleDraft    *ui.Signal[string]
	editingTitle  *ui.Signal[bool]
	hideViewed    *ui.Signal[bool]
	fileSel       *ui.Signal[string]
	sinceSel      *ui.Signal[string]
}

func newPRData(number int) *prData {
	return &prData{
		number:       number,
		md:           markdown.Options{Theme: detail.MarkdownTheme()},
		ver:          ui.NewSignal(0),
		viewed:       map[string]bool{},
		busy:         ui.NewSignal(""),
		draft:        ui.NewSignal(""),
		titleDraft:   ui.NewSignal(""),
		editingTitle: ui.NewSignal(false),
		hideViewed:   ui.NewSignal(false),
		fileSel:      ui.NewSignal(""),
		sinceSel:     ui.NewSignal(""),
	}
}

func (d *prData) touch() {
	d.ver.Set(d.ver.Peek() + 1)
}

func (d *prData) track() *prData {
	d.ver.Get()
	return d
}

func (d *prData) editThreads(fn func(threads []github.Thread) []github.Thread) {
	threads := slices.Clone(d.threads)
	for i := range threads {
		threads[i].Comments = slices.Clone(threads[i].Comments)
	}
	d.threads = fn(threads)
	d.touch()
}

func (d *prData) editTimeline(fn func(events []TimelineEvent) []TimelineEvent) {
	d.timeline = fn(slices.Clone(d.timeline))
	d.touch()
}

type detailResult struct {
	pr       github.PullRequest
	files    []github.PRFile
	checks   []checkRow
	timeline []TimelineEvent
	reviews  []github.Review
	threads  []github.Thread
	commits  []github.Commit
	viewed   map[string]bool
	ov       Overview
	hasOv    bool
	since    []github.PRFile
	sinceSHA string
	partErrs []string
	err      error
}

func fetchDetail(ctx context.Context, be Backend, repo github.Remote, number int) detailResult {
	pr, err := be.Get(ctx, repo, number)
	if err != nil {
		return detailResult{err: err}
	}
	res := detailResult{pr: pr}
	var wg sync.WaitGroup
	var mu sync.Mutex
	var rest []github.Check
	var runs []CheckRun
	run := func(name string, fn func() error) {
		wg.Add(1)
		applog.Go(func() {
			defer wg.Done()
			if err := fn(); err != nil {
				mu.Lock()
				res.partErrs = append(res.partErrs, fmt.Sprintf(checkNameFmt, name, ghshared.ErrorText(err)))
				mu.Unlock()
			}
		})
	}
	run("files", func() (err error) { res.files, err = be.Files(ctx, repo, number); return })
	run("checks", func() (err error) { rest, err = be.Checks(ctx, repo, pr.HeadSHA); return })
	run("timeline", func() (err error) { res.timeline, err = be.Timeline(ctx, repo, number); return })
	run("reviews", func() (err error) { res.reviews, err = be.Reviews(ctx, repo, number); return })
	run("review threads", func() (err error) { res.threads, err = be.ReviewThreads(ctx, repo, number); return })
	run("commits", func() (err error) { res.commits, err = be.Commits(ctx, repo, number); return })
	run("viewed files", func() (err error) { res.viewed, err = be.ViewedFiles(ctx, repo, number); return })
	run("overview", func() (err error) {
		res.ov, err = be.Overview(ctx, repo, number, pr.BaseRef)
		res.hasOv = err == nil
		if err == nil {
			runs = res.ov.Checks
		}
		return
	})
	wg.Wait()
	res.checks = enrichChecks(rest, runs)
	if sha := lastReviewedSHA(res.reviews, res.ov.Viewer, pr.HeadSHA); sha != "" {
		cmp, err := be.Compare(ctx, repo, sha, pr.HeadSHA)
		if err != nil {
			res.partErrs = append(res.partErrs, fmt.Sprintf(checkNameFmt, "changes since last review", ghshared.ErrorText(err)))
		} else {
			res.since, res.sinceSHA = cmp.Files, sha
		}
	}
	slices.Sort(res.partErrs)
	slices.SortStableFunc(res.timeline, func(a, b TimelineEvent) int { return a.Time.Compare(b.Time) })
	return res
}

func lastReviewedSHA(reviews []github.Review, viewer, head string) string {
	if viewer == "" {
		return ""
	}
	var latest github.Review
	for _, r := range reviews {
		if r.Author == viewer && r.State != reviewPending && r.CommitID != "" && r.Submitted.After(latest.Submitted) {
			latest = r
		}
	}
	if latest.CommitID == head {
		return ""
	}
	return latest.CommitID
}

func (p *PRs) showRestored(number int) {
	d := p.dataFor(number)
	if !d.loaded && !d.loading && d.err == nil {
		p.loadDetail(d)
	}
	p.detailView(d)
}

func (p *PRs) loadDetail(d *prData) {
	d.loading, d.stale = true, false
	d.touch()
	be, repo, number := p.be, p.repo, d.number
	ghshared.Latest(&p.Session, &d.gen, func(ctx context.Context) detailResult {
		return fetchDetail(ctx, be, repo, number)
	}, func(res detailResult) { p.applyDetail(d, res) })
}

func (p *PRs) applyDetail(d *prData, res detailResult) {
	d.loading = false
	d.loadedAt = p.env.Now()
	if res.err != nil {
		d.err = res.err
		d.touch()
		p.AuthFailure(res.err)
		return
	}
	d.err, d.partErrs = nil, res.partErrs
	d.loaded = true
	d.pr = res.pr
	d.files, d.checks, d.timeline, d.reviews, d.threads, d.commits = res.files, res.checks, res.timeline, res.reviews, res.threads, res.commits
	d.ov, d.hasOv, d.since, d.sinceSHA = res.ov, res.hasOv, res.since, res.sinceSHA
	if res.viewed != nil {
		d.viewed = res.viewed
	}
	if d.pr.NodeID == "" {
		d.pr.NodeID = res.ov.ID
	}
	if res.ov.Viewer != "" {
		p.viewer = res.ov.Viewer
	}
	d.pendingReview = pendingReviewID(res.reviews)
	d.baseSHA = ""
	var plain []github.Check
	for _, c := range res.checks {
		plain = append(plain, c.Check)
	}
	d.touch()
	p.setCheck(d.number, summarizeChecks(plain))
	p.updateCurrent(func(c *currentPR) {
		if c.pr != nil && c.pr.Number == d.number {
			pr := res.pr
			c.pr = &pr
		}
	})
	if d.openedTitle == "" && d.pr.Title != "" {
		d.openedTitle = d.pr.Title
		p.Host.OpenView(detailID(p.repo, d.number), detailTitle(d.number, d.pr.Title), func() { p.detailView(d) })
	}
}

func (p *PRs) mutate(d *prData, status, failure string, work func(ctx context.Context, be Backend) error) {
	be := p.be
	p.Act(d.busy, status, failure, func(ctx context.Context) (func(), error) {
		if err := work(ctx, be); err != nil {
			return nil, err
		}
		return func() { p.loadDetail(d) }, nil
	})
}

func (p *PRs) postComment(d *prData) {
	be, repo, number := p.be, p.repo, d.number
	p.PostComment(d.busy, d.draft.Peek(), func(ctx context.Context, body string) (github.Comment, error) {
		return be.AddComment(ctx, repo, number, body)
	}, func(comment github.Comment) {
		d.editTimeline(func(events []TimelineEvent) []TimelineEvent {
			return append(events, TimelineEvent{Kind: "IssueComment", ID: comment.ID, DatabaseID: comment.DatabaseID, Actor: comment.Author, Time: comment.Created, Body: comment.Body, URL: comment.URL, CanEdit: true, CanDelete: true})
		})
		d.draft.Set("")
	})
}

func (p *PRs) markReady(d *prData) {
	repo, number := p.repo, d.number
	p.mutate(d, "Marking ready", "Cannot mark pull request ready", func(ctx context.Context, be Backend) error {
		return be.MarkReady(ctx, repo, number)
	})
}

func (p *PRs) convertToDraft(d *prData) {
	id := d.pr.NodeID
	p.mutate(d, "Converting to draft", "Cannot convert to draft", func(ctx context.Context, be Backend) error {
		return be.ConvertToDraft(ctx, id)
	})
}

func (p *PRs) setState(d *prData, state string) {
	repo, number := p.repo, d.number
	label, failure := "Closing", "Cannot close pull request"
	if state == github.StateOpen {
		label, failure = "Reopening", "Cannot reopen pull request"
	}
	p.mutate(d, label, failure, func(ctx context.Context, be Backend) error {
		_, err := be.EditIssue(ctx, repo, number, github.IssueEdit{State: &state})
		return err
	})
}

func (p *PRs) saveTitle(d *prData, title string) {
	title = trimmed(title)
	if title == "" || title == d.pr.Title {
		d.editingTitle.Set(false)
		return
	}
	repo, number := p.repo, d.number
	d.editingTitle.Set(false)
	p.mutate(d, "Saving title", "Cannot change the title", func(ctx context.Context, be Backend) error {
		_, err := be.EditIssue(ctx, repo, number, github.IssueEdit{Title: &title})
		return err
	})
}

func (p *PRs) openBodyEditor(d *prData) {
	repo, number := p.repo, d.number
	p.openDialog(dialog{
		title:       fmt.Sprintf("Edit Description of #%d", number),
		placeholder: "Describe the changes (Markdown is supported)",
		action:      "Save",
		body:        d.pr.Body,
		submit: func(ctx context.Context, in dialogInput) (func(), error) {
			body := in.body
			if _, err := p.be.EditIssue(ctx, repo, number, github.IssueEdit{Body: &body}); err != nil {
				return nil, err
			}
			return func() { p.loadDetail(d) }, nil
		},
	})
}

func (p *PRs) revert(d *prData) {
	id := d.pr.NodeID
	number := d.number
	p.confirmThen(fmt.Sprintf("Revert #%d?", number), "GitHub opens a new pull request that reverts the changes.", "Revert", func() {
		be := p.be
		p.Act(d.busy, "Reverting", "Cannot revert the pull request", func(ctx context.Context) (func(), error) {
			n, err := be.Revert(ctx, id)
			if err != nil {
				return nil, err
			}
			return func() { p.openPR(n, nil) }, nil
		})
	})
}

func (p *PRs) discardReview(d *prData) {
	id := d.pendingReview
	if id == "" {
		return
	}
	p.confirmThen("Discard your pending review?", "Its draft comments are deleted.", "Discard", func() {
		p.mutate(d, "Discarding review", "Cannot discard the review", func(ctx context.Context, be Backend) error { return be.DeleteReview(ctx, id) })
	})
}

func (p *PRs) setViewed(d *prData, path string, viewed bool) {
	d.setViewedLocal(path, viewed)
	id, be := d.pr.NodeID, p.be
	p.Act(d.busy, "Saving viewed state", "Cannot save the viewed state", func(ctx context.Context) (func(), error) {
		if err := be.SetViewed(ctx, id, path, viewed); err != nil {
			return func() { d.setViewedLocal(path, !viewed) }, err
		}
		return nil, nil
	})
}

func (d *prData) setViewedLocal(path string, viewed bool) {
	d.viewed = maps.Clone(d.viewed)
	d.viewed[path] = viewed
	d.touch()
}

func (p *PRs) react(d *prData, e TimelineEvent, content string) {
	on := true
	for _, r := range e.Reactions {
		if r.Content == content && r.Viewer {
			on = false
		}
	}
	id := e.ID
	p.mutate(d, "Saving reaction", "Cannot save the reaction", func(ctx context.Context, be Backend) error { return be.React(ctx, id, content, on) })
}

func (p *PRs) editComment(d *prData, e TimelineEvent) {
	kind := commentIssue
	p.openDialog(dialog{
		title:       "Edit Comment",
		placeholder: "Comment",
		action:      "Save",
		body:        e.Body,
		validate:    requireBody("The comment cannot be empty."),
		submit: func(ctx context.Context, in dialogInput) (func(), error) {
			if err := p.be.EditComment(ctx, kind, e.ID, in.body); err != nil {
				return nil, err
			}
			return func() {
				d.editTimeline(func(events []TimelineEvent) []TimelineEvent {
					for i := range events {
						if events[i].ID == e.ID {
							events[i].Body = in.body
						}
					}
					return events
				})
			}, nil
		},
	})
}

func (p *PRs) deleteComment(d *prData, e TimelineEvent) {
	p.confirmThen("Delete this comment?", "This cannot be undone.", "Delete", func() {
		id := e.ID
		be := p.be
		p.Act(d.busy, "Deleting comment", "Cannot delete the comment", func(ctx context.Context) (func(), error) {
			if err := be.DeleteComment(ctx, commentIssue, id); err != nil {
				return nil, err
			}
			return func() {
				d.editTimeline(func(events []TimelineEvent) []TimelineEvent {
					return slices.DeleteFunc(events, func(x TimelineEvent) bool { return x.ID == id })
				})
			}, nil
		})
	})
}

type detailPoll struct {
	loadedAt time.Time
	loaded   bool
	loading  bool
	stale    bool
}

func (p *PRs) detailRefresh(d *prData) {
	c := ui.Current()
	var cancel func()
	ui.OnCleanup(func() {
		if cancel != nil {
			cancel()
		}
	})
	ui.Watch(func() detailPoll {
		d.track()
		return detailPoll{loadedAt: d.loadedAt, loaded: d.loaded, loading: d.loading, stale: d.stale}
	}, func(poll, _ detailPoll) {
		if cancel != nil {
			cancel()
			cancel = nil
		}
		switch {
		case poll.loading:
		case poll.stale:
			p.loadDetail(d)
		case poll.loaded:
			wait := poll.loadedAt.Add(autoRefreshInterval).Sub(p.env.Now())
			if wait <= 0 {
				p.loadDetail(d)
				return
			}
			cancel = c.After(wait, func() { p.loadDetail(d) })
		}
	})
}

func (d *prData) isOpen() bool {
	return d.pr.State == github.StateOpen && !d.pr.Merged
}

func (d *prData) commentCount(path string) int {
	n := 0
	for _, t := range d.threads {
		if t.Path == path {
			n += len(t.Comments)
		}
	}
	return n
}

func (d *prData) visibleFiles() []github.PRFile {
	if !d.hideViewed.Get() {
		return d.files
	}
	var out []github.PRFile
	for _, f := range d.files {
		if !d.viewed[f.Path] {
			out = append(out, f)
		}
	}
	return out
}

func (d *prData) viewedCount() int {
	n := 0
	for _, f := range d.files {
		if d.viewed[f.Path] {
			n++
		}
	}
	return n
}
