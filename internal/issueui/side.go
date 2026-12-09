package issueui

import (
	"fmt"
	"slices"
	"strconv"
	"strings"

	"github.com/ZerGo0/editor/internal/applog"
	"github.com/ZerGo0/editor/internal/design"
	"github.com/ZerGo0/editor/internal/design/action"
	"github.com/ZerGo0/editor/internal/design/badge"
	"github.com/ZerGo0/editor/internal/design/feedback"
	"github.com/ZerGo0/editor/internal/design/list"
	"github.com/ZerGo0/editor/internal/design/token"
	"github.com/ZerGo0/editor/internal/ghshared"
	"github.com/ZerGo0/editor/internal/github"
	"github.com/ZerGo0/editor/internal/icons"
	"github.com/ZerGo0/editor/internal/plural"
	"github.com/egoist/mygo/style"
	"github.com/egoist/mygo/ui"
)

const (
	sectionSearchID    = "search"
	sectionIDPrefix    = "query-"
	searchLabel        = "Search Results"
	searchPlaceholder  = "Search issues (GitHub syntax)"
	repoQualifier      = "repo:"
	repoQueryPrefix    = "repo:${owner}/${repository} "
	noMilestoneTitle   = "No Milestone"
	issueMetaSeparator = " · "
)

type (
	section     = ghshared.Section[github.Issue, Query]
	sectionData = ghshared.SectionData[github.Issue]
)

func newSection(id string, q Query, open bool) *section {
	return ghshared.NewSection[github.Issue](id, open, q)
}

type sideState struct {
	sections []*section
	search   *ui.Signal[*section]
	field    *ui.Signal[string]
	selected *ui.Signal[string]
}

func newSideState(queries []Query) *sideState {
	s := &sideState{search: ui.NewSignal[*section](nil), field: ui.NewSignal(""), selected: ui.NewSignal("")}
	for n, q := range queries {
		s.sections = append(s.sections, newSection(sectionIDPrefix+strconv.Itoa(n), q, n == 0))
	}
	return s
}

func (s *sideState) all() []*section {
	if search := s.search.Get(); search != nil {
		return append([]*section{search}, s.sections...)
	}
	return s.sections
}

type rowKind int

const (
	rowHeader rowKind = iota
	rowGroup
	rowIssue
	rowMore
	rowLoading
	rowNote
	rowError
)

type sideRow struct {
	kind  rowKind
	sec   *section
	issue github.Issue
	text  string
	err   error
	open  bool
	count int
}

func (r sideRow) key() string {
	if r.kind == rowIssue {
		return fmt.Sprintf("issue:%s:%d", r.sec.ID, r.issue.Number)
	}
	return fmt.Sprintf("%d:%s:%s", r.kind, r.sec.ID, r.text)
}

func (r sideRow) label() string {
	switch r.kind {
	case rowHeader:
		return r.sec.Meta.Label
	case rowIssue:
		return fmt.Sprintf("%s, #%d by %s", r.issue.Title, r.issue.Number, r.issue.Author)
	case rowMore:
		return "Load more"
	}
	return r.text
}

func (i *Issues) expandQuery(query string) string {
	return expandTemplate(query, map[string]string{varUser: i.user, varOwner: i.repo.Owner, varRepository: i.repo.Name})
}

func appendUnique(items, more []github.Issue) []github.Issue {
	for _, issue := range more {
		if !slices.ContainsFunc(items, func(x github.Issue) bool { return x.Number == issue.Number }) {
			items = append(items, issue)
		}
	}
	return items
}

func (i *Issues) loadSection(s *section, more bool) {
	gen, page := s.Begin(more)
	query := i.expandQuery(s.Meta.Query)
	be := i.be
	applog.Go(func() {
		result, err := be.SearchIssues(i.Ctx, query, page)
		i.Post(func() {
			if gen != s.Gen {
				return
			}
			s.Update(func(d *sectionData) {
				d.Loading = false
				if err != nil {
					d.Err = err
					return
				}
				d.Err, d.Loaded, d.Page, d.More, d.Total = nil, true, page, result.HasMore, result.Total
				if more {
					d.Items = appendUnique(d.Items, result.Issues)
					return
				}
				d.Items = result.Issues
			})
			i.AuthFailure(err)
		})
	})
}

func (i *Issues) runSearch(text string) {
	side := i.side.Peek()
	text = trimmed(text)
	if text == "" {
		side.search.Set(nil)
		return
	}
	query := text
	if !strings.Contains(text, repoQualifier) {
		query = repoQueryPrefix + text
	}
	s := newSection(sectionSearchID, Query{Label: searchLabel, Query: query}, true)
	side.search.Set(s)
	i.loadSection(s, false)
}

func (s *sideState) needsLoad() bool {
	return slices.ContainsFunc(s.all(), (*section).NeedsLoad)
}

func (i *Issues) ensureLoaded(side *sideState) {
	for _, s := range ui.Untrack(side.all) {
		if ui.Untrack(s.NeedsLoad) {
			i.loadSection(s, false)
		}
	}
}

type issueGroup struct {
	title string
	items []int
}

func groupByMilestoneTitle(items []github.Issue) []issueGroup {
	var groups []issueGroup
	var none issueGroup
	for n, issue := range items {
		title := milestoneTitle(issue)
		if title == "" {
			none.items = append(none.items, n)
			continue
		}
		at := slices.IndexFunc(groups, func(g issueGroup) bool { return g.title == title })
		if at < 0 {
			groups = append(groups, issueGroup{title: title})
			at = len(groups) - 1
		}
		groups[at].items = append(groups[at].items, n)
	}
	if len(none.items) > 0 {
		none.title = noMilestoneTitle
		groups = append(groups, none)
	}
	return groups
}

func sideRows(side *sideState) []sideRow {
	return ghshared.SectionRows(side.all(), func(s *section, open bool, count int) sideRow {
		return sideRow{kind: rowHeader, sec: s, open: open, count: count}
	}, sectionRows)
}

func sectionRows(s *section, d sectionData) []sideRow {
	switch {
	case d.Err != nil && len(d.Items) == 0:
		return []sideRow{{kind: rowError, sec: s, err: d.Err}}
	case d.Loading && len(d.Items) == 0:
		return []sideRow{{kind: rowLoading, sec: s, text: "Loading..."}}
	case d.Loaded && len(d.Items) == 0:
		return []sideRow{{kind: rowNote, sec: s, text: "No issues found. Refresh to check again."}}
	}
	var rows []sideRow
	if s.Meta.groupsByMilestone() {
		for _, g := range groupByMilestoneTitle(d.Items) {
			rows = append(rows, sideRow{kind: rowGroup, sec: s, text: g.title})
			for _, n := range g.items {
				rows = append(rows, sideRow{kind: rowIssue, sec: s, issue: d.Items[n]})
			}
		}
	} else {
		for _, issue := range d.Items {
			rows = append(rows, sideRow{kind: rowIssue, sec: s, issue: issue})
		}
	}
	switch {
	case d.Err != nil:
		rows = append(rows, sideRow{kind: rowError, sec: s, err: d.Err})
	case d.Loading:
		rows = append(rows, sideRow{kind: rowLoading, sec: s, text: "Loading..."})
	case d.More:
		rows = append(rows, sideRow{kind: rowMore, sec: s})
	}
	return rows
}

func (i *Issues) retrySection(s *section) {
	i.loadSection(s, s.Retry())
}

func (i *Issues) selectedRow() (sideRow, bool) {
	side := i.side.Peek()
	if side == nil {
		return sideRow{}, false
	}
	return ghshared.SelectedRow(func() []sideRow { return sideRows(side) }, sideRow.key, side.selected)
}

func (i *Issues) selectedIssue() *github.Issue {
	r, ok := i.selectedRow()
	if !ok || r.kind != rowIssue {
		return nil
	}
	return &r.issue
}

type sideKey struct {
	closed bool
	side   *sideState
}

func (i *Issues) SideView() {
	ui.DynamicOn(func() sideKey {
		if i.Closed() {
			return sideKey{closed: true}
		}
		if !i.ready() {
			return sideKey{}
		}
		return sideKey{side: i.side.Get()}
	}, func(k sideKey) {
		switch {
		case k.closed:
		case k.side == nil:
			i.ConnectionView(func() github.Remote { return i.repo })
		default:
			i.sideList(k.side)
		}
	})
}

func (i *Issues) sideList(side *sideState) {
	ui.Watch(side.needsLoad, func(need, _ bool) {
		if need {
			i.ensureLoaded(side)
		}
	})
	ui.Column().Style(style.Grow(1), style.Width(style.Fill), style.MinHeight(0)).Children(func() {
		ghshared.SideSearch("Search issues", searchPlaceholder, side.field, func() bool { return side.search.Peek() != nil }, i.runSearch)
		ghshared.SideList(func() []sideRow { return sideRows(side) }, sideRow.key, list.ViewOptions[sideRow, string]{Label: "Issues", Tree: true, RowLabel: sideRow.label, Select: side.selected}, i.sideItem, i.activate, sideRow.headerOpen)
	})
}

func (i *Issues) SideActions() {
	ui.Show(i.ready, func() {
		action.IconButton(icons.Plus, "Create Issue", action.IconOptions{ID: "create"}).OnClick(func() { i.openCreate(createDraft{}) })
		action.IconButton(icons.Refresh, "Refresh Issues", action.IconOptions{ID: "refresh"}).OnClick(i.refresh)
	})
}

func (r sideRow) headerOpen() *ui.Signal[bool] {
	if r.kind == rowHeader {
		return r.sec.Open
	}
	return nil
}

func (i *Issues) activate(r sideRow) {
	switch r.kind {
	case rowHeader:
		r.sec.Toggle()
	case rowIssue:
		i.openIssue(r.issue.Number, &r.issue)
	case rowMore:
		i.loadSection(r.sec, true)
	case rowError:
		i.retrySection(r.sec)
	}
}

func (i *Issues) sideItem(r sideRow) list.Item {
	switch r.kind {
	case rowHeader:
		return list.Item{Label: r.sec.Meta.Label, Strong: true, Branch: true, Open: r.open, Count: r.count, OnClick: r.sec.Toggle}
	case rowGroup:
		return list.Item{Depth: 1, Label: r.text, Strong: true, Muted: true}
	case rowIssue:
		return i.issueItem(r)
	case rowMore:
		return list.Item{Depth: 1, Label: r.label(), OnClick: func() { i.loadSection(r.sec, true) }}
	case rowLoading:
		return list.Item{Depth: 1, Muted: true, Label: r.text, Leading: func() { feedback.Spinner(r.text) }}
	case rowNote:
		return list.Item{Depth: 1, Muted: true, Label: r.text, Tooltip: r.text}
	case rowError:
		return ghshared.ErrorItem(r.err, func() { i.retrySection(r.sec) })
	}
	return list.Item{}
}

func (i *Issues) issueItem(r sideRow) list.Item {
	pal := token.Of()
	issue := r.issue
	depth := 1
	if r.sec.Meta.groupsByMilestone() {
		depth++
	}
	description := "#" + strconv.Itoa(issue.Number)
	if when := ghshared.RelativeTime(i.env.Now(), issue.Updated); when != "" {
		description += issueMetaSeparator + when
	}
	svg := icons.Dot
	if !isOpen(issue) {
		svg = icons.Check
	}
	return list.Item{
		Depth:         depth,
		Label:         issue.Title,
		Description:   description,
		Tooltip:       issueTooltip(issue),
		TrailingWidth: issueTrailingWidth(issue),
		Leading: func() {
			ui.Icon(svg).Style(style.Width(token.IconSize.Px()), style.Height(token.IconSize.Px()), style.TextColor(pal.Tone(stateTone(issue))), style.NoShrink(true)).Label(stateLabel(issue))
		},
		Trailing: func() {
			if issue.Comments > 0 {
				commentCount(issue.Comments)
			}
			if issue.Author != "" {
				badge.Avatar(issue.Author, token.AvatarSize)
			}
		},
		OnClick: func() { i.openIssue(issue.Number, &issue) },
		Menu:    func(m *ui.Menu) { i.issueMenu(m, issue) },
	}
}

func commentCount(n int) {
	p := token.Of()
	design.Inline(token.GapTight, func() {
		ui.Icon(icons.Comment).Style(style.Width(token.IconSizeSmall.Px()), style.Height(token.IconSizeSmall.Px()), style.TextColor(p.Icon), style.NoShrink(true)).AccessHidden(true)
		token.TextLabel.Apply(ui.Text(strconv.Itoa(n))).Style(style.TextColor(p.Text.Secondary), style.SingleLine(true)).AccessHidden(true)
	}).Style(style.Shrink(0)).Label(plural.Count(n, "comment", "comments"))
}

func issueTrailingWidth(issue github.Issue) float32 {
	var w float32
	if issue.Author != "" {
		w += token.AvatarSize.Px() + token.GapInline.Px()
	}
	if issue.Comments > 0 {
		digits := ui.ShapeText(strconv.Itoa(issue.Comments), style.Of(style.FontSize(token.TextLabel.Px()), style.FontWeight(style.Weight(token.TextLabel.Weight()))), 0).Width
		w += token.IconSizeSmall.Px() + token.GapTight.Px() + digits + token.GapInline.Px()
	}
	return w
}

func issueTooltip(issue github.Issue) string {
	tip := issue.Title
	if issue.Author != "" {
		tip += "\nby " + issue.Author
	}
	if len(issue.Labels) == 0 {
		return tip
	}
	names := make([]string, len(issue.Labels))
	for i, l := range issue.Labels {
		names[i] = l.Name
	}
	return tip + "\n" + strings.Join(names, ", ")
}

func (i *Issues) issueMenu(m *ui.Menu, issue github.Issue) {
	c := ui.Current()
	m.Item("Open").OnClick(func() {
		i.openIssue(issue.Number, &issue)
	})
	m.Item("Start Working").Disabled(i.working.busy.Peek() != "").OnClick(func() {
		i.startWorking(issue.Number, &issue)
	})
	m.Separator()
	m.Item("Open on GitHub").Disabled(issue.URL == "").OnClick(func() {
		openExternal(issue.URL)
	})
	m.Item("Copy Link").Disabled(issue.URL == "").OnClick(func() {
		c.WriteClipboard(issue.URL)
	})
}
