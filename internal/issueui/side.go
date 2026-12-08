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
	"github.com/ZerGo0/editor/internal/design/field"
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

type section struct {
	id    string
	query Query
	open  *ui.Signal[bool]
	data  *ui.Signal[sectionData]
	gen   int
}

type sectionData struct {
	items   []github.Issue
	page    int
	more    bool
	total   int
	loading bool
	loaded  bool
	stale   bool
	err     error
}

func newSection(id string, q Query, open bool) *section {
	return &section{id: id, query: q, open: ui.NewSignal(open), data: ui.NewSignalFunc(sectionData{}, nil)}
}

func (s *section) update(fn func(d *sectionData)) {
	d := s.data.Peek()
	fn(&d)
	s.data.Set(d)
}

func (s *section) toggle() {
	s.open.Set(!s.open.Peek())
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
		return fmt.Sprintf("issue:%s:%d", r.sec.id, r.issue.Number)
	}
	return fmt.Sprintf("%d:%s:%s", r.kind, r.sec.id, r.text)
}

func (r sideRow) label() string {
	switch r.kind {
	case rowHeader:
		return r.sec.query.Label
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
	s.gen++
	gen := s.gen
	page := 1
	s.update(func(d *sectionData) {
		d.loading, d.stale = true, false
		if more {
			page = d.page + 1
		}
	})
	query := i.expandQuery(s.query.Query)
	be := i.be
	applog.Go(func() {
		result, err := be.SearchIssues(i.Ctx, query, page)
		i.Post(func() {
			if gen != s.gen {
				return
			}
			s.update(func(d *sectionData) {
				d.loading = false
				if err != nil {
					d.err = err
					return
				}
				d.err, d.loaded, d.page, d.more, d.total = nil, true, page, result.HasMore, result.Total
				if more {
					d.items = appendUnique(d.items, result.Issues)
					return
				}
				d.items = result.Issues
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

func (s *section) needsLoad() bool {
	d := s.data.Get()
	return s.open.Get() && !d.loading && (d.stale || !d.loaded && d.err == nil)
}

func (s *sideState) needsLoad() bool {
	return slices.ContainsFunc(s.all(), (*section).needsLoad)
}

func (i *Issues) ensureLoaded(side *sideState) {
	for _, s := range ui.Untrack(side.all) {
		if ui.Untrack(s.needsLoad) {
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
	var rows []sideRow
	for _, s := range side.all() {
		d := s.data.Get()
		open := s.open.Get()
		rows = append(rows, sideRow{kind: rowHeader, sec: s, open: open, count: len(d.items)})
		if open {
			rows = append(rows, sectionRows(s, d)...)
		}
	}
	return rows
}

func sectionRows(s *section, d sectionData) []sideRow {
	switch {
	case d.err != nil && len(d.items) == 0:
		return []sideRow{{kind: rowError, sec: s, err: d.err}}
	case d.loading && len(d.items) == 0:
		return []sideRow{{kind: rowLoading, sec: s, text: "Loading..."}}
	case d.loaded && len(d.items) == 0:
		return []sideRow{{kind: rowNote, sec: s, text: "No issues found. Refresh to check again."}}
	}
	var rows []sideRow
	if s.query.groupsByMilestone() {
		for _, g := range groupByMilestoneTitle(d.items) {
			rows = append(rows, sideRow{kind: rowGroup, sec: s, text: g.title})
			for _, n := range g.items {
				rows = append(rows, sideRow{kind: rowIssue, sec: s, issue: d.items[n]})
			}
		}
	} else {
		for _, issue := range d.items {
			rows = append(rows, sideRow{kind: rowIssue, sec: s, issue: issue})
		}
	}
	switch {
	case d.err != nil:
		rows = append(rows, sideRow{kind: rowError, sec: s, err: d.err})
	case d.loading:
		rows = append(rows, sideRow{kind: rowLoading, sec: s, text: "Loading..."})
	case d.more:
		rows = append(rows, sideRow{kind: rowMore, sec: s})
	}
	return rows
}

func (i *Issues) retrySection(s *section) {
	more := false
	s.update(func(d *sectionData) {
		d.err = nil
		more = d.loaded && len(d.items) > 0
	})
	i.loadSection(s, more)
}

func (i *Issues) selectedRow() (sideRow, bool) {
	side := i.side.Peek()
	if side == nil {
		return sideRow{}, false
	}
	key := side.selected.Peek()
	rows := ui.Untrack(func() []sideRow { return sideRows(side) })
	at := slices.IndexFunc(rows, func(r sideRow) bool { return r.key() == key })
	if at < 0 {
		return sideRow{}, false
	}
	return rows[at], true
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
			ghshared.StateView(func() ghshared.StateMessage { return i.StateMessage(i.repo.Host) }, i.Connect)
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
		i.sideSearch(side)
		list.View(func() []sideRow { return sideRows(side) }, sideRow.key, list.ViewOptions[sideRow, string]{Label: "Issues", Tree: true, RowLabel: sideRow.label, Select: side.selected}, i.sideItem).OnKey(func(k ui.KeyEvent) bool {
			r, ok := i.selectedRow()
			switch {
			case !ok:
				return false
			case k.Mods == 0 && k.Key == ui.KeyEnter:
				i.activate(r)
				return true
			}
			return r.kind == rowHeader && ghshared.ToggleSectionWithArrows(r.sec.open, k)
		})
	})
}

func (i *Issues) SideActions() {
	ui.Show(i.ready, func() {
		action.IconButton(icons.Plus, "Create Issue", action.IconOptions{ID: "create"}).OnClick(func() { i.openCreate(createDraft{}) })
		action.IconButton(icons.Refresh, "Refresh Issues", action.IconOptions{ID: "refresh"}).OnClick(i.refresh)
	})
}

func (i *Issues) sideSearch(side *sideState) {
	ui.Column().Style(style.Width(style.Fill), style.Padding(token.GapInline.Px(), token.PadRow.Px(), token.GapControl.Px(), token.PadRow.Px()), style.NoShrink(true)).Children(func() {
		field.SearchInput("Search issues", side.field, field.SearchOptions{Placeholder: searchPlaceholder, ID: "search"}).OnSubmit(func() {
			i.runSearch(side.field.Peek())
		})
	})
	ui.Watch(side.field.Get, func(text, _ string) {
		if text == "" && side.search.Peek() != nil {
			i.runSearch("")
		}
	})
}

func (i *Issues) activate(r sideRow) {
	switch r.kind {
	case rowHeader:
		r.sec.toggle()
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
		return list.Item{Label: r.sec.query.Label, Strong: true, Branch: true, Open: r.open, Count: r.count, OnClick: r.sec.toggle}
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
	if r.sec.query.groupsByMilestone() {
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
