package prui

import (
	"context"
	"fmt"
	"path"
	"slices"
	"strconv"
	"time"

	"github.com/ZerGo0/editor/internal/applog"
	"github.com/ZerGo0/editor/internal/design/action"
	"github.com/ZerGo0/editor/internal/design/badge"
	"github.com/ZerGo0/editor/internal/design/feedback"
	"github.com/ZerGo0/editor/internal/design/list"
	"github.com/ZerGo0/editor/internal/design/token"
	"github.com/ZerGo0/editor/internal/ghshared"
	"github.com/ZerGo0/editor/internal/github"
	"github.com/ZerGo0/editor/internal/icons"
	"github.com/egoist/mygo/style"
	"github.com/egoist/mygo/ui"
)

const (
	sectionCurrent  = "current"
	sectionChanges  = "changes"
	sectionReview   = "review"
	sectionAssigned = "assigned"
	sectionCreated  = "created"
	sectionAll      = "all"
	sectionLocal    = "local"
	sectionSearch   = "search"

	searchPlaceholder = "Search pull requests (GitHub syntax)"
	prMetaSeparator   = " · "
	selfQualifier     = "@me"
	sideViewName      = "Pull Requests"
	notificationsName = "Notifications"
	doubleClickWindow = time.Second
)

type sectionMeta struct {
	title string
	query string
	opts  github.ListOptions
	local bool
}

type (
	section     = ghshared.Section[github.PullRequest, sectionMeta]
	sectionData = ghshared.SectionData[github.PullRequest]
)

func newSection(id, title string, open bool) *section {
	return ghshared.NewSection[github.PullRequest](id, open, sectionMeta{title: title})
}

type sideState struct {
	current  *section
	changes  *section
	review   *section
	assigned *section
	created  *section
	all      *section
	local    *section
	search   *ui.Signal[*section]
	custom   *ui.Signal[[]*section]
	field    *ui.Signal[string]
	selected *ui.Signal[string]

	toggledAt time.Time
}

func newSideState() *sideState {
	s := &sideState{
		current:  newSection(sectionCurrent, "Current Branch", true),
		changes:  newSection(sectionChanges, "Changes in Pull Request", true),
		review:   newSection(sectionReview, "Waiting for My Review", true),
		assigned: newSection(sectionAssigned, "Assigned to Me", false),
		created:  newSection(sectionCreated, "Created by Me", false),
		all:      newSection(sectionAll, "All Open", false),
		local:    newSection(sectionLocal, "Local Pull Request Branches", false),
		search:   ui.NewSignal[*section](nil),
		custom:   ui.NewSignalFunc[[]*section](nil, nil),
		field:    ui.NewSignal(""),
		selected: ui.NewSignal(""),
	}
	s.review.Meta.opts = github.ListOptions{ReviewRequested: selfQualifier}
	s.assigned.Meta.opts = github.ListOptions{Assignee: selfQualifier}
	s.created.Meta.opts = github.ListOptions{Author: selfQualifier}
	s.local.Meta.local = true
	return s
}

func (s *sideState) sections() []*section {
	var list []*section
	if search := s.search.Get(); search != nil {
		list = append(list, search)
	}
	list = append(list, s.local, s.review, s.assigned, s.created, s.all)
	return append(list, s.custom.Get()...)
}

type rowKind int

const (
	rowHeader rowKind = iota
	rowPR
	rowCreate
	rowMore
	rowLoading
	rowNote
	rowError
	rowFile
	rowReviewOpen
	rowReviewExit
	rowReviewHide
)

type sideRow struct {
	kind     rowKind
	sec      *section
	pr       github.PullRequest
	check    checkState
	file     github.PRFile
	viewed   bool
	canView  bool
	comments int
	data     *prData
	text     string
	err      error
	open     bool
	count    int
	busy     bool
}

func (r sideRow) key() string {
	switch r.kind {
	case rowPR:
		return fmt.Sprintf("pr:%s:%d", r.sec.ID, r.pr.Number)
	case rowFile:
		return "file:" + r.file.Path
	}
	return fmt.Sprintf("%d:%s", r.kind, r.sec.ID)
}

func (r sideRow) label() string {
	switch r.kind {
	case rowHeader:
		return r.sec.Meta.title
	case rowPR:
		label := fmt.Sprintf("%s, #%d by %s", r.pr.Title, r.pr.Number, r.pr.Author)
		if text := checkStateLabel(r.check); text != "" {
			label += ", " + text
		}
		return label
	case rowFile:
		return r.file.Path
	case rowMore:
		return "Load more"
	case rowCreate:
		return "Create Pull Request"
	case rowReviewOpen:
		return "Open Pull Request"
	case rowReviewExit:
		return "Exit Review Mode"
	case rowReviewHide:
		return "Hide viewed files"
	}
	return r.text
}

func (p *PRs) loadSection(s *section, more bool) {
	gen, page := s.Begin(more)
	opts := s.Meta.opts
	opts.State, opts.Page, opts.PerPage = github.StateOpen, page, pageSize
	be, repo, local := p.be, p.repo, s.Meta.local
	names := append([]string(nil), p.locals...)
	applog.Go(func() {
		var items []github.PullRequest
		var err error
		if local {
			items, err = be.LocalBranchPRs(p.Ctx, repo, names)
		} else {
			items, err = be.List(p.Ctx, repo, opts)
		}
		p.Post(func() {
			if gen != s.Gen {
				return
			}
			s.Update(func(d *sectionData) {
				d.Loading = false
				if err != nil {
					d.Err = err
					return
				}
				d.Err, d.Loaded, d.Page, d.More = nil, true, page, !local && len(items) >= pageSize
				if more {
					d.Items = appendUnique(d.Items, items)
					return
				}
				d.Items = items
			})
			p.AuthFailure(err)
		})
	})
}

func (p *PRs) runSearch(query string) {
	side := p.side.Peek()
	if query == "" {
		side.search.Set(nil)
		return
	}
	s := newSearchSection(query)
	side.search.Set(s)
	p.loadSection(s, false)
}

func newSearchSection(query string) *section {
	s := newSection(sectionSearch, "Search Results", true)
	s.Meta.query, s.Meta.opts = query, github.ListOptions{Query: query}
	return s
}

func (p *PRs) sideNeedsLoad(side *sideState) bool {
	return slices.ContainsFunc(side.sections(), (*section).NeedsLoad) || p.changesNeedLoad(side)
}

func (p *PRs) changesNeedLoad(side *sideState) bool {
	pr := p.current.Get().pr
	if pr == nil || !side.changes.Open.Get() {
		return false
	}
	p.detailSet.Get()
	d := p.details[pr.Number]
	if d == nil {
		return true
	}
	d.ver.Get()
	return !d.loading && (d.stale || !d.loaded && d.err == nil)
}

func (p *PRs) ensureLoaded(side *sideState) {
	for _, s := range ui.Untrack(side.sections) {
		if ui.Untrack(s.NeedsLoad) {
			p.loadSection(s, false)
		}
	}
	if !ui.Untrack(func() bool { return p.changesNeedLoad(side) }) {
		return
	}
	pr := p.current.Peek().pr
	d := p.dataFor(pr.Number)
	if d.pr.Title == "" {
		d.pr = *pr
		d.touch()
	}
	p.loadDetail(d)
}

func (p *PRs) autoRefresh() {
	c := ui.Current()
	var cancel func()
	ui.OnCleanup(func() {
		if cancel != nil {
			cancel()
		}
	})
	ui.Watch(p.refreshed.Get, func(at, _ time.Time) {
		if cancel != nil {
			cancel()
			cancel = nil
		}
		wait := at.Add(autoRefreshInterval).Sub(p.env.Now())
		if wait <= 0 {
			p.refresh()
			return
		}
		cancel = c.After(wait, p.refresh)
	})
}

func (p *PRs) sideRows(side *sideState) []sideRow {
	cur := p.current.Get()
	branch := p.branch.Get()
	open := side.current.Open.Get()
	rows := []sideRow{{kind: rowHeader, sec: side.current, open: open, text: branch.Name}}
	if open {
		rows = append(rows, p.currentRows(side.current, cur, branch)...)
	}
	if cur.pr != nil {
		rows = append(rows, p.reviewRows(side.changes, cur.pr.Number)...)
	}
	return append(rows, ghshared.SectionRows(side.sections(), func(s *section, open bool, count int) sideRow {
		return sideRow{kind: rowHeader, sec: s, open: open, count: count}
	}, p.sectionRows)...)
}

func (p *PRs) reviewRows(sec *section, number int) []sideRow {
	p.detailSet.Get()
	d := p.details[number]
	open := sec.Open.Get()
	header := sideRow{kind: rowHeader, sec: sec, open: open}
	if d != nil {
		d.ver.Get()
		if d.loaded {
			header.text = fmt.Sprintf("%d/%d", d.viewedCount(), len(d.files))
		}
	}
	rows := []sideRow{header}
	if !open {
		return rows
	}
	rows = append(rows, sideRow{kind: rowReviewOpen, sec: sec, data: d}, sideRow{kind: rowReviewExit, sec: sec, data: d, busy: p.checkoutBusy.Get() != ""})
	if d != nil && d.loaded && d.viewedCount() > 0 {
		rows = append(rows, sideRow{kind: rowReviewHide, sec: sec, data: d})
	}
	switch {
	case d == nil || !d.loaded && d.err == nil:
		return append(rows, sideRow{kind: rowLoading, sec: sec, text: "Loading changes..."})
	case !d.loaded:
		return append(rows, sideRow{kind: rowError, sec: sec, err: d.err, data: d})
	case len(d.files) == 0:
		return append(rows, sideRow{kind: rowNote, sec: sec, text: "No changes."})
	}
	files := d.visibleFiles()
	if len(files) == 0 {
		return append(rows, sideRow{kind: rowNote, sec: sec, text: "Every file is marked as viewed."})
	}
	for _, f := range files {
		rows = append(rows, sideRow{kind: rowFile, sec: sec, file: f, data: d, viewed: d.viewed[f.Path], canView: d.pr.NodeID != "", comments: d.commentCount(f.Path)})
	}
	return rows
}

func (p *PRs) currentRows(sec *section, cur currentPR, branch branchInfo) []sideRow {
	switch {
	case cur.pr != nil:
		return []sideRow{{kind: rowPR, sec: sec, pr: *cur.pr, check: p.checkOf(cur.pr.Number)}}
	case cur.err != nil:
		return []sideRow{{kind: rowError, sec: sec, err: cur.err}}
	case cur.loading || !cur.loaded:
		return []sideRow{{kind: rowLoading, sec: sec, text: "Looking for a pull request..."}}
	case branch.Name == "":
		return []sideRow{{kind: rowNote, sec: sec, text: "HEAD is detached. Check out a branch to create a pull request."}}
	}
	return []sideRow{{kind: rowNote, sec: sec, text: "No pull request for " + branch.Name + "."}, {kind: rowCreate, sec: sec, text: branch.Name}}
}

func (p *PRs) sectionRows(sec *section, d sectionData) []sideRow {
	switch {
	case d.Err != nil && len(d.Items) == 0:
		return []sideRow{{kind: rowError, sec: sec, err: d.Err}}
	case d.Loading && len(d.Items) == 0:
		return []sideRow{{kind: rowLoading, sec: sec, text: "Loading..."}}
	case d.Loaded && len(d.Items) == 0:
		return []sideRow{{kind: rowNote, sec: sec, text: "No pull requests"}}
	}
	var rows []sideRow
	for _, pr := range d.Items {
		rows = append(rows, sideRow{kind: rowPR, sec: sec, pr: pr, check: p.checkOf(pr.Number)})
	}
	switch {
	case d.Err != nil:
		rows = append(rows, sideRow{kind: rowError, sec: sec, err: d.Err})
	case d.Loading:
		rows = append(rows, sideRow{kind: rowLoading, sec: sec, text: "Loading..."})
	case d.More:
		rows = append(rows, sideRow{kind: rowMore, sec: sec})
	}
	return rows
}

func (p *PRs) retrySection(sec *section, d *prData) {
	side := p.side.Peek()
	switch {
	case sec == side.current:
		p.updateCurrent(func(c *currentPR) { c.err = nil })
		p.refreshCurrent()
	case sec == side.changes && d != nil:
		d.err = nil
		d.touch()
		p.loadDetail(d)
	default:
		p.loadSection(sec, sec.Retry())
	}
}

func (p *PRs) Title() string {
	return sideViewName
}

func (p *PRs) Badge() int {
	if p.Closed() || !p.ready() {
		return 0
	}
	return len(p.side.Get().review.Data.Get().Items)
}

func (p *PRs) FocusList() bool {
	if !p.Ready() || p.listRef == nil {
		return false
	}
	p.listRef.Focus()
	return true
}

type sideKey struct {
	closed bool
	side   *sideState
}

func (p *PRs) SideView() {
	ui.DynamicOn(func() sideKey {
		switch {
		case p.Closed():
			return sideKey{closed: true}
		case !p.ready():
			return sideKey{}
		}
		return sideKey{side: p.side.Get()}
	}, func(k sideKey) {
		switch {
		case k.closed:
		case k.side == nil:
			p.stateView()
		default:
			p.sideList(k.side)
		}
	})
}

func (p *PRs) sideList(side *sideState) {
	p.autoRefresh()
	ui.Watch(func() bool { return p.sideNeedsLoad(side) }, func(need, _ bool) {
		if need {
			p.ensureLoaded(side)
		}
	})
	ui.Column().Style(style.Grow(1), style.Width(style.Fill), style.MinHeight(0)).Children(func() {
		ghshared.SideSearch("Search pull requests", searchPlaceholder, side.field, func() bool { return side.search.Peek() != nil }, p.runSearch)
		p.listRef = ghshared.SideList(func() []sideRow { return p.sideRows(side) }, sideRow.key, list.ViewOptions[sideRow, string]{Label: "Pull requests", Tree: true, RowLabel: sideRow.label, Select: side.selected}, p.sideItem, p.activate, sideRow.headerOpen)
	})
}

func (p *PRs) SideActions() {
	ui.Show(p.Ready, func() {
		action.IconButton(icons.Refresh, "Refresh", action.IconOptions{ID: "refresh"}).OnClick(p.refresh)
	})
}

func (r sideRow) headerOpen() *ui.Signal[bool] {
	if r.kind == rowHeader {
		return r.sec.Open
	}
	return nil
}

func (p *PRs) activate(r sideRow) {
	switch r.kind {
	case rowHeader:
		r.sec.Toggle()
	case rowPR:
		p.openPR(r.pr.Number, &r.pr)
	case rowFile:
		p.openDiff(r.data, r.file, diffSpec{mode: modePR})
	case rowCreate:
		p.openCreate()
	case rowReviewOpen:
		p.openCurrent()
	case rowReviewExit:
		if p.checkoutBusy.Peek() == "" {
			p.exitReview()
		}
	case rowReviewHide:
		r.data.hideViewed.Set(!r.data.hideViewed.Peek())
	case rowMore:
		p.loadSection(r.sec, true)
	case rowError:
		p.retrySection(r.sec, r.data)
	}
}

func (p *PRs) sideItem(r sideRow) list.Item {
	switch r.kind {
	case rowHeader:
		return p.headerItem(r)
	case rowPR:
		return p.prItem(r)
	case rowFile:
		return p.fileItem(r)
	case rowReviewOpen:
		return list.Item{Depth: 1, Icon: icons.PullRequest, Label: r.label(), OnClick: func() { p.activate(r) }}
	case rowReviewExit:
		return list.Item{Depth: 1, Icon: icons.Close, Label: r.label(), Muted: r.busy, OnClick: func() { p.activate(r) }}
	case rowReviewHide:
		return list.Item{Depth: 1, Content: r.data.hideViewedCheckbox}
	case rowCreate:
		return list.Item{Depth: 1, Icon: icons.Plus, Label: r.label(), Strong: true, OnClick: func() { p.activate(r) }}
	case rowMore:
		return list.Item{Depth: 1, Label: r.label(), OnClick: func() { p.activate(r) }}
	case rowLoading:
		return list.Item{Depth: 1, Muted: true, Label: r.text, Leading: func() { feedback.Spinner(r.text) }}
	case rowNote:
		return list.Item{Depth: 1, Muted: true, Label: r.text, Tooltip: r.text}
	case rowError:
		return ghshared.ErrorItem(r.err, func() { p.retrySection(r.sec, r.data) })
	}
	return list.Item{}
}

func (p *PRs) clickHeader(sec *section) {
	side, now := p.side.Peek(), ui.Current().Now()
	if now.Sub(side.toggledAt) <= doubleClickWindow {
		return
	}
	side.toggledAt = now
	sec.Toggle()
}

func (p *PRs) headerItem(r sideRow) list.Item {
	it := list.Item{Label: r.sec.Meta.title, Strong: true, Branch: true, Open: r.open, OnClick: func() { p.clickHeader(r.sec) }, Menu: func(m *ui.Menu) { p.sectionMenu(m, r.sec) }}
	if r.text != "" {
		it.Description = r.text
	} else {
		it.Count = r.count
	}
	return it
}

var prIconShape = style.Of(style.Width(token.IconSize.Px()), style.Height(token.IconSize.Px()), style.NoShrink(true))

func prTooltip(pr *github.PullRequest) string {
	if pr.Author == "" {
		return pr.Title
	}
	return pr.Title + "\nby " + pr.Author
}

func (p *PRs) prItem(r sideRow) list.Item {
	pal := token.Of()
	pr := r.pr
	description := "#" + strconv.Itoa(pr.Number)
	if when := ghshared.RelativeTime(p.env.Now(), pr.Updated); when != "" {
		description += prMetaSeparator + when
	}
	_, _, hasCheck := checkAppearance(r.check)
	trailing := token.GapInline.Px()
	if hasCheck {
		trailing += token.IconSizeSmall.Px() + token.GapInline.Px()
	}
	if pr.Author != "" {
		trailing += token.AvatarSize.Px()
	}
	var pills []list.Pill
	if pr.Draft {
		pills = append(pills, list.Pill{Text: prStateDraft})
	}
	return list.Item{
		Depth:         1,
		Label:         pr.Title,
		Description:   description,
		Pills:         pills,
		TrailingWidth: trailing,
		Tooltip:       prTooltip(&pr),
		Leading: func() {
			ui.Icon(icons.PullRequest).Style(prIconShape, style.TextColor(pal.Tone(stateTone(pr)))).AccessHidden(true)
		},
		Trailing: func() {
			checkIcon(r.check)
			if pr.Author != "" {
				badge.Avatar(pr.Author, token.AvatarSize)
			}
		},
		OnClick: func() { p.openPR(pr.Number, &pr) },
		Menu:    func(m *ui.Menu) { p.prMenu(m, &pr) },
	}
}

func (p *PRs) fileItem(r sideRow) list.Item {
	d, f := r.data, r.file
	it := list.Item{
		Depth:       1,
		Label:       path.Base(f.Path),
		Description: pathDir(f.Path),
		Tooltip:     f.Path,
		Git:         fileGitStatus(f.Status),
		Count:       r.comments,
		OnClick:     func() { p.openDiff(d, f, diffSpec{mode: modePR}) },
	}
	if r.canView {
		it.Leading = func() { p.viewedBox(d, f.Path, r.viewed) }
	}
	return it
}

func (p *PRs) viewedBox(d *prData, filePath string, viewed bool) {
	on := ui.NewSignal(viewed)
	action.Checkbox("", on, action.ChoiceOptions{ID: "viewed"}).Label("Viewed " + filePath).OnChange(func() { p.setViewed(d, filePath, on.Peek()) })
}

func pathDir(p string) string {
	if dir := path.Dir(p); dir != "." {
		return dir
	}
	return ""
}

func fileGitStatus(status string) token.GitStatus {
	switch status {
	case statusAdded:
		return token.GitAdded
	case statusRemoved:
		return token.GitDeleted
	case statusRenamed:
		return token.GitRenamed
	}
	return token.GitModified
}

func (p *PRs) sectionMenu(m *ui.Menu, sec *section) {
	side := p.side.Peek()
	m.Item("Refresh").OnClick(p.refresh)
	switch {
	case sec == side.search.Peek():
		m.Separator()
		m.Item("Save Query...").OnClick(p.askSaveQuery)
		m.Item("Clear Search").OnClick(func() {
			p.runSearch("")
			side.field.Set("")
		})
	case slices.Contains(side.custom.Peek(), sec):
		m.Separator()
		m.Item("Edit Query...").OnClick(func() {
			p.Host.Ask("Edit Query", "Save", sec.Meta.query, func(v string) error { return p.editQuery(sec, v) })
		})
		m.Item("Remove Query").OnClick(func() {
			p.removeQuery(sec)
		})
	}
}

func (p *PRs) prMenu(m *ui.Menu, pr *github.PullRequest) {
	c := ui.Current()
	m.Item("Open Pull Request").OnClick(func() {
		p.openPR(pr.Number, pr)
	})
	m.Item("Open on GitHub").Disabled(pr.URL == "").OnClick(func() {
		openExternal(pr.URL)
	})
	m.Item("Copy Link").Disabled(pr.URL == "").OnClick(func() {
		c.WriteClipboard(pr.URL)
	})
	m.Separator()
	m.Item("Checkout").OnClick(func() {
		p.checkoutPR(pr.Number, p.checkoutBusy)
	})
}

func (p *PRs) exitReview() {
	pr := p.current.Peek().pr
	if pr == nil || pr.BaseRef == "" {
		p.Host.Notify("The current branch has no pull request.")
		return
	}
	local, base := p.local, pr.BaseRef
	p.Act(p.checkoutBusy, "Checking out "+base, "Cannot check out "+base, func(ctx context.Context) (func(), error) {
		if err := local.Checkout(ctx, base, false); err != nil {
			return nil, err
		}
		return func() {
			p.closeReviewTabs()
			p.Host.Notify("Checked out " + base)
			p.BranchChanged()
		}, nil
	})
}

func (p *PRs) askSaveQuery() {
	search := p.side.Peek().search.Peek()
	if search == nil {
		p.Host.Notify("Search for pull requests first, then save the query.")
		return
	}
	query := search.Meta.query
	p.Host.Ask("Save Query", "Save", query, func(label string) error { return p.addQuery(label, query) })
}
