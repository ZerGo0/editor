package gitui

import (
	"fmt"
	"math"
	"slices"
	"strings"
	"time"

	"github.com/ZerGo0/editor/internal/applog"
	"github.com/ZerGo0/editor/internal/design"
	"github.com/ZerGo0/editor/internal/design/action"
	"github.com/ZerGo0/editor/internal/design/feedback"
	"github.com/ZerGo0/editor/internal/design/field"
	"github.com/ZerGo0/editor/internal/design/list"
	"github.com/ZerGo0/editor/internal/design/token"
	"github.com/ZerGo0/editor/internal/git"
	"github.com/ZerGo0/editor/internal/icons"
	"github.com/egoist/mygo/style"
	"github.com/egoist/mygo/ui"
)

const (
	logNearEnd      = 60
	defaultLogSplit = 64
	filterDelay     = 300 * time.Millisecond
	maxBadges       = 3
	labelSeparator  = ", "
	focusPageLimit  = 20
	allBranches     = "All Branches"
	currentBranch   = "Current Branch"
	branchLabel     = "Filter by Branch"
	minHashFilter   = 4
	maxHashFilter   = 40
)

type logFilter struct {
	text   string
	branch string
	author string
	path   string
}

// TODO(mygo 1.0): ui.ListState is gone: List takes items, a key and a row function; selection is a *ui.Signal[K] or a *ui.Set[K]
type logState struct {
	g          *Git
	fixedPath  string
	started    bool
	split      float32
	selected   int
	list       ui.ListState
	filter     logFilter
	applied    logFilter
	timer      *time.Timer
	commits    []git.Commit
	logged     int
	pinned     string
	graph      []git.GraphRow
	loading    bool
	done       bool
	err        error
	gen        int
	focus      string
	focusPages int
	details    commitDetails
	focusList  bool
	listWidth  float32
	measured   bool
}

func newLogState(g *Git, fixedPath string) *logState {
	s := &logState{g: g, fixedPath: fixedPath, split: defaultLogSplit, selected: -1}
	s.filter.branch = s.defaultBranch()
	s.applied = s.filter
	s.details.selected = -1
	return s
}

func (s *logState) defaultBranch() string {
	if s.fixedPath != "" {
		return currentBranch
	}
	return allBranches
}

func (s *logState) stopTimer() {
	if s.timer != nil {
		s.timer.Stop()
	}
}

func (s *logState) filtered() bool {
	f := s.applied
	return f.text != "" || f.author != "" || f.path != "" || f.branch != s.defaultBranch()
}

func (s *logState) showsGraph() bool {
	f := s.applied
	return s.fixedPath == "" && f.text == "" && f.author == "" && f.path == ""
}

func (s *logState) options(skip int) git.LogOptions {
	f := s.applied
	o := git.LogOptions{Max: s.g.logPageSize(), Skip: skip, Author: f.author, Grep: f.text}
	switch f.branch {
	case allBranches:
		o.All = true
	case currentBranch, "":
	default:
		o.Revs = []string{f.branch}
	}
	if s.fixedPath != "" {
		o.Paths, o.Follow = []string{s.fixedPath}, true
	} else if f.path != "" {
		o.Paths = []string{f.path}
	}
	return o
}

func isHashLike(s string) bool {
	if len(s) < minHashFilter || len(s) > maxHashFilter {
		return false
	}
	for _, r := range s {
		if !strings.ContainsRune("0123456789abcdefABCDEF", r) {
			return false
		}
	}
	return true
}

func (s *logState) reload() {
	s.gen++
	s.commits, s.graph, s.done, s.err, s.loading = nil, nil, false, nil, false
	s.logged, s.pinned = 0, ""
	s.selected = -1
	s.details = commitDetails{selected: -1}
	s.loadPage()
}

func (s *logState) loadPage() {
	g := s.g
	if s.loading || s.done || !g.ready() {
		return
	}
	s.loading = true
	gen, skip, r, text := s.gen, s.logged, g.repo, s.applied.text
	opts := s.options(skip)
	applog.Go(func() {
		page, err := r.Log(g.ctx, opts)
		logged := len(page)
		full := logged == opts.Max
		pinned := ""
		if err == nil && skip == 0 && isHashLike(text) {
			if hit, herr := r.Log(g.ctx, git.LogOptions{Revs: []string{text}, Max: 1}); herr == nil {
				if page = prependMissing(hit, page); len(page) > logged {
					pinned = page[0].OID
				}
			}
		}
		g.post(func() {
			if gen != s.gen {
				return
			}
			s.loading = false
			if err != nil {
				s.err = err
				return
			}
			s.err = nil
			s.logged += logged
			if skip == 0 {
				s.pinned = pinned
			} else if s.pinned != "" {
				page = slices.DeleteFunc(page, func(c git.Commit) bool { return c.OID == s.pinned })
			}
			s.commits = append(s.commits, page...)
			s.done = !full
			s.graph = nil
			if s.showsGraph() {
				s.graph = git.Lanes(s.commits)
			}
			s.applyFocus()
		})
	})
}

func prependMissing(hits, page []git.Commit) []git.Commit {
	for _, h := range hits {
		found := false
		for _, c := range page {
			if c.OID == h.OID {
				found = true
				break
			}
		}
		if !found {
			page = append([]git.Commit{h}, page...)
		}
	}
	return page
}

func (s *logState) scheduleApply() {
	if s.timer != nil {
		s.timer.Stop()
	}
	s.timer = time.AfterFunc(filterDelay, func() { s.g.post(s.applyFilter) })
}

func (s *logState) applyFilter() {
	if s.filter == s.applied {
		return
	}
	s.applied = s.filter
	s.reload()
}

func (s *logState) resetFilters() {
	s.filter = logFilter{branch: s.defaultBranch()}
	s.applyFilter()
}

func (s *logState) focusCommit(oid string) {
	s.focus, s.focusPages = oid, 0
	if s.filtered() {
		s.resetFilters()
	}
	if !s.started {
		s.started = true
		s.reload()
		return
	}
	s.applyFocus()
}

func (s *logState) applyFocus() {
	if s.focus == "" {
		return
	}
	for i, c := range s.commits {
		if strings.HasPrefix(c.OID, s.focus) {
			s.selected, s.focus = i, ""
			s.list.ScrollTo(i, style.Center)
			return
		}
	}
	if s.done || s.focusPages >= focusPageLimit {
		s.g.h.Notify("Commit " + shortHash(s.focus) + " is not in the loaded log.")
		s.focus = ""
		return
	}
	s.focusPages++
	s.loadPage()
}

func (s *logState) selectedCommit() (git.Commit, bool) {
	if s.selected < 0 || s.selected >= len(s.commits) {
		return git.Commit{}, false
	}
	return s.commits[s.selected], true
}

func commitCount(n int, complete bool) string {
	more := ""
	if !complete {
		more = "+"
	}
	noun := "commits"
	if n == 1 && complete {
		noun = "commit"
	}
	return fmt.Sprintf("%d%s %s", n, more, noun)
}

func (g *Git) LogPanel() {
	ui.Column().Style(style.Width(style.Fill), style.Height(style.Fill)).Children(func() {
		if g.gate() {
			g.log.view()
		}
	})
}

func (s *logState) view() {
	if !s.started {
		s.started = true
		s.reload()
	}
	s.filterBar()
	// TODO(mygo 1.0): ui.SplitPercent takes a signal in 1.0, not a pointer: keep s.split in a *ui.Signal and pass it
	// TODO(mygo 1.0): SplitReset is a split's .Reset in 1.0, called before Style
	ui.SplitPercent(&s.split, func() { s.listView() }, func() { s.detailsView() }).SplitReset(defaultLogSplit).Style(style.Grow(1), style.Width(style.Fill), style.MinHeight(0))
}

func (s *logState) filterBar() {
	sizedToolbarRow("Log Filters", token.ViewTitleHeight.Px()-token.BorderWidth.Px(), func() {
		changed := false
		filterField := func(label, placeholder, id string, value *string) {
			// TODO(mygo 1.0): .MaxWidth(token.FieldWidthSmall.Px()) became an attribute of a style made once, as the view runs once: if it changes, give the attribute a signal or a function reading signals, s.MaxWidth(func() … {…}), or the style s.Dynamic(func() s.Attr {…})
			ui.Row().Style(style.Grow(1), style.Basis(0), style.MinWidth(0), style.MaxWidth(token.FieldWidthSmall.Px())).Role(ui.RoleGroup).Label(label + " Field").Children(func() {
				if field.TextInput(label, value, field.InputOptions{Placeholder: placeholder, ID: id}).Changed() {
					changed = true
				}
			})
		}
		filterField("Filter by Text", "Text or hash", "text", &s.filter.text)
		if action.SelectButton(branchLabel, s.filter.branch, action.SelectOptions{ID: "branch"}).Grow(1).Basis(0).MinWidth(0).MaxWidth(token.FieldWidthSmall.Px()).Clicked() {
			s.g.openBranchPicker(branchLabel, s.filterBranch, allBranches, currentBranch)
		}
		filterField("Filter by User", "User", "author", &s.filter.author)
		if s.fixedPath == "" {
			filterField("Filter by Path", "Path", "path", &s.filter.path)
		}
		if changed {
			s.scheduleApply()
		}
		if s.filter != (logFilter{branch: s.defaultBranch()}) && iconButton("Reset Filters", icons.Close, false) {
			s.resetFilters()
		}
		design.Spacer()
		if s.loading {
			feedback.Spinner("Loading commits")
		}
		secondary(commitCount(len(s.commits), s.done)).Style(style.SingleLine(true), style.NoShrink(true))
		if iconButton("Refresh Log", icons.Refresh, false) {
			s.reload()
		}
	})
}

func (s *logState) filterBranch(ref string) {
	s.filter.branch = ref
	s.applyFilter()
}

func (g *Git) remoteSet() map[string]bool {
	set := map[string]bool{}
	for _, r := range g.remoteList() {
		set[r.Name] = true
	}
	return set
}

func (s *logState) listView() {
	c := ui.Current()
	switch {
	case len(s.commits) == 0 && s.err != nil:
		errorState("Cannot load the log", s.err, s.reload)
		return
	case len(s.commits) == 0 && (s.loading || !s.done):
		s.skeleton("Loading commits")
		return
	case len(s.commits) == 0 && s.filtered():
		emptyState("No matching results", "Change or reset the filters.")
		return
	case len(s.commits) == 0:
		emptyState("No commits yet", "Commit your changes to start the history.")
		return
	}
	commits := s.commits
	s.list.Key = func(i int) any { return commits[i].OID }
	now, remotes := c.Now(), s.g.remoteSet()
	s.list.Label = func(i int) string { return commitAccessName(commits[i], remotes, now) }
	s.list.Selected = &s.selected
	s.list.RowHeight = token.RowHeight.Px()
	s.list.NearEnd = logNearEnd
	s.list.EndReached = func(int) { s.loadPage() }
	lanes := logLanes{rows: s.graph}
	if s.graph != nil {
		lanes.width = graphWidth(s.graph)
	}
	ui.Column().Style(style.Width(style.Fill), style.Height(style.Fill)).Children(func() {
		s.columnHeader(lanes.width)
		// TODO(mygo 1.0): ui.List takes the items and a key in 1.0, not a *ListState: ui.List(items, func(it T) K { … }, func(it T, r ui.ListRow) { … }); what ListState held are the list's methods (.Select, .SelectMany, .FollowEnd, .RowHeight…)
		l := ui.List(&s.list, len(commits)).Key("log").Style(style.Grow(1), style.Width(style.Fill), style.MinHeight(0), style.Background(style.Transparent)).Label("Commits")
		// TODO(mygo 1.0): .Rows is not in 1.0: see docs/ui/migration.md
		l.Rows(func(row ui.ListRow) {
			rc := row.Context
			st := list.State{Selected: row.Selected(), Focused: row.ListFocused(), Hovered: row.Hovered()}
			// TODO(mygo 1.0): item reads ui.Current() itself in 1.0, where this call gave it a context taken elsewhere: call it while that window's view, handlers or effects run, or keep the context in a parameter of another type
			list.Row(rc, st, s.item(row.Index, commits[row.Index], lanes, remotes, st.Selected && st.Focused))
		})
		if cm, ok := s.selectedCommit(); ok {
			l.OnSubmit(func() {
				s.open(cm)
			})
			copyRevisionShortcut(l, cm)
		}
		if s.focusList {
			// TODO(mygo 1.0): .Focus() gives the focus once and returns nothing in 1.0 (called every frame, it kept it): in a view, .AutoFocus(); from a handler, el.Focus()
			l.Focus()
			s.focusList = false
		}
		if w := l.Bounds().W; w != s.listWidth || !s.measured {
			s.listWidth, s.measured = w, true
			// TODO(mygo 1.0): c.Invalidate is gone: change a signal, and what reads it updates (from a goroutine, in c.Post)
			c.Invalidate()
		}
		// TODO(mygo 1.0): this if runs once, as the view is made: if it depends on state, use ui.Show, ui.For or ui.Dynamic
		if s.err != nil {
			// TODO(mygo 1.0): .Padding(token.GapStack.Px()) became an attribute of a style made once, as the view runs once: if it changes, give the attribute a signal or a function reading signals, s.Padding(func() … {…}), or the style s.Dynamic(func() s.Attr {…})
			// TODO(mygo 1.0): .Gap(token.GapControl.Px()) became an attribute of a style made once, as the view runs once: if it changes, give the attribute a signal or a function reading signals, s.Gap(func() … {…}), or the style s.Dynamic(func() s.Attr {…})
			ui.Row().Style(style.Width(style.Fill), style.Padding(token.GapStack.Px(), token.PadView.Px()), style.Gap(token.GapControl.Px()), style.Align(style.Center)).Children(func() {
				errorText(s.err.Error()).Style(style.Grow(1), style.Shrink(1), style.MinWidth(0))
				if smallButton("Retry", false) {
					s.err = nil
					s.loadPage()
				}
			})
		}
	})
	if cm, ok := s.selectedCommit(); ok && s.details.oid != cm.OID {
		s.loadDetails(cm)
	}
}

func commitAccessName(cm git.Commit, remotes map[string]bool, now time.Time) string {
	parts := []string{cm.Subject}
	for _, r := range refBadges(cm.Refs, remotes) {
		parts = append(parts, r.name)
	}
	for _, s := range []string{cm.Author, formatTime(cm.AuthorTime, now)} {
		if s != "" {
			parts = append(parts, s)
		}
	}
	return strings.Join(parts, labelSeparator)
}

type logColumns struct {
	tags   int
	author bool
	date   bool
	hash   bool
	slack  float32
}

func (s *logState) rowRoom(gw float32) float32 {
	return s.listWidth - 2*token.PadRow.Px() - gw - token.GapRowIcon.Px()
}

func authorWidth() float32 { return token.ColumnMedium.Px() + token.ColumnSmall.Px()/half }

func tagSlot() float32 { return authorWidth() + token.GapInline.Px() }

func subjectMin() float32 { return 2 * token.ColumnMedium.Px() }

func (s *logState) widths() logWidths {
	if s.g == nil {
		return logWidths{}
	}
	return s.g.layout.Columns
}

func (cols *logColumns) shown(col logColumn) *bool {
	switch col {
	case colAuthor:
		return &cols.author
	case colDate:
		return &cols.date
	}
	return &cols.hash
}

func (s *logState) columns(gw float32, refs int) logColumns {
	if s.listWidth == 0 {
		return logColumns{}
	}
	room := s.rowRoom(gw)
	budget := room - subjectMin()
	gap := columnGap()
	widths := s.widths()
	var cols logColumns
	for col := range logColumnCount {
		if w := widths.of(col); budget-tagSlot() >= w+gap {
			*cols.shown(col) = true
			budget -= w + gap
		}
	}
	cols.slack = max(budget-tagSlot(), 0)
	cols.tags = min(refs, max(int(budget/tagSlot()), 0))
	return cols
}

type logLanes struct {
	rows  []git.GraphRow
	width float32
}

func (s *logState) item(i int, cm git.Commit, lanes logLanes, remotes map[string]bool, active bool) list.Item {
	graph, gw := lanes.rows, lanes.width
	merge := len(cm.Parents) > 1
	p := token.Of()
	return list.Item{
		Label: cm.Subject,
		Leading: func() {
			if gw == 0 || i >= len(graph) {
				return
			}
			gr := graph[i]
			// TODO(mygo 1.0): .Width(gw) became an attribute of a style made once, as the view runs once: if it changes, give the attribute a signal or a function reading signals, s.Width(func() … {…}), or the style s.Dynamic(func() s.Attr {…})
			// TODO(mygo 1.0): .Height(token.RowHeight.Px()) became an attribute of a style made once, as the view runs once: if it changes, give the attribute a signal or a function reading signals, s.Height(func() … {…}), or the style s.Dynamic(func() s.Attr {…})
			ui.Box().Style(style.Width(gw), style.Height(token.RowHeight.Px()), style.NoShrink(true)).AccessHidden(true).Draw(func(pt *ui.Painter, r ui.Rect) {
				drawGraphRow(pt, r, p, p.Layer.Panel, gr, merge)
			})
		},
		Content: func() {
			s.rowContent(cm, gw, s.columns(gw, len(refBadges(cm.Refs, remotes))), active, remotes)
		},
		Menu: func(m *ui.Menu) { s.commitMenu(m, cm) },
	}
}

func (s *logState) rowContent(cm git.Commit, gw float32, cols logColumns, active bool, remotes map[string]bool) {
	c := ui.Current()
	p := token.Of()
	color, muted := p.Text.Primary, p.Text.Secondary
	switch {
	case active:
		color, muted = p.List.ActiveSelectionText, p.List.ActiveSelectionSecondary
	case len(cm.Parents) > 1:
		color = p.Git.Ignored
	}
	cell := func(text string, col logColumn) {
		token.TextLabel.Apply(ui.Text(text)).TextColor(muted).SingleLine().Width(s.widths().of(col)).Shrink(0)
	}
	row := ui.Row().Style(style.Grow(1), style.MinWidth(0), style.Gap(columnGap()), style.Align(style.Center))
	if room := s.rowRoom(gw); s.listWidth > 0 && room > 0 {
		// TODO(mygo 1.0): .MaxWidth is an attribute now: put s.MaxWidth(…) in the element's Style, given a signal or a function of the state
		row.MaxWidth(float32(math.Floor(float64(room))))
	}
	row.Children(func() {
		token.TextBody.Apply(ui.Text(cm.Subject)).TextColor(color).SingleLine().Grow(1).Shrink(1).MinWidth(0).AccessHidden(true)
		if cols.tags > 0 {
			// TODO(mygo 1.0): .Gap(token.GapInline.Px()) became an attribute of a style made once, as the view runs once: if it changes, give the attribute a signal or a function reading signals, s.Gap(func() … {…}), or the style s.Dynamic(func() s.Attr {…})
			ui.Row().Style(style.Gap(token.GapInline.Px()), style.Align(style.Center), style.NoShrink(true)).Children(func() { refTags(cm.Refs, remotes, cols.tags) })
		}
		if cols.author {
			cell(cm.Author, colAuthor)
		}
		if cols.date {
			cell(formatTime(cm.AuthorTime, c.Now()), colDate)
		}
		if cols.hash {
			cell(shortHash(cm.OID), colHash)
		}
	})
}

func (s *logState) skeleton(label string) {
	c := ui.Current()
	commits := placeholderCommits(c.Now())
	graph := git.Lanes(commits)
	lanes := logLanes{rows: graph, width: graphWidth(graph)}
	el := list.Skeleton(label, len(commits), func(i int) list.Item { return s.item(i, commits[i], lanes, nil, false) })
	if w := el.Bounds().W; w != s.listWidth {
		s.listWidth = w
		// TODO(mygo 1.0): c.Invalidate is gone: change a signal, and what reads it updates (from a goroutine, in c.Post)
		c.Invalidate()
	}
}
