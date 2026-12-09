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
	"github.com/ZerGo0/editor/internal/ghshared"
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

type logFields struct {
	text   *ui.Signal[string]
	branch *ui.Signal[string]
	author *ui.Signal[string]
	path   *ui.Signal[string]
}

func newLogFields(f logFilter) logFields {
	return logFields{text: ui.NewSignal(f.text), branch: ui.NewSignal(f.branch), author: ui.NewSignal(f.author), path: ui.NewSignal(f.path)}
}

func (l logFields) read(get func(*ui.Signal[string]) string) logFilter {
	return logFilter{text: get(l.text), branch: get(l.branch), author: get(l.author), path: get(l.path)}
}

func (l logFields) value() logFilter { return l.read((*ui.Signal[string]).Get) }

func (l logFields) peek() logFilter { return l.read((*ui.Signal[string]).Peek) }

func (l logFields) set(f logFilter) {
	l.text.Set(f.text)
	l.branch.Set(f.branch)
	l.author.Set(f.author)
	l.path.Set(f.path)
}

type logData struct {
	commits []git.Commit
	rows    []git.GraphRow
}

type logEntry struct {
	commit  git.Commit
	lane    git.GraphRow
	width   float32
	refs    int
	remotes map[string]bool
}

type logKind int

const (
	logFailed logKind = iota
	logLoading
	logNoMatch
	logEmpty
	logShown
)

type logState struct {
	g          *Git
	fixedPath  string
	started    bool
	split      *ui.Signal[float32]
	selected   *ui.Signal[string]
	edit       logFields
	applied    *ui.Signal[logFilter]
	timer      *time.Timer
	data       *ui.Signal[logData]
	lanesWidth *ui.Memo[float32]
	logged     int
	pinned     string
	loading    *ui.Signal[bool]
	done       *ui.Signal[bool]
	err        *ui.Signal[error]
	gen        int
	focus      string
	focusPages int
	details    commitDetails
	focusList  *ui.Signal[bool]
	listWidth  *ui.Signal[float32]
	list       *ui.ListElement[logEntry, string]
	reveal     string
}

func newLogState(g *Git, fixedPath string) *logState {
	s := &logState{
		g: g, fixedPath: fixedPath,
		split:     ui.NewSignal[float32](defaultLogSplit),
		selected:  ui.NewSignal(""),
		data:      ui.NewSignalFunc(logData{}, nil),
		loading:   ui.NewSignal(false),
		done:      ui.NewSignal(false),
		err:       ui.NewSignalFunc[error](nil, nil),
		focusList: ui.NewSignal(false),
		listWidth: ui.NewSignal[float32](0),
		details:   newCommitDetails(),
	}
	def := logFilter{branch: s.defaultBranch()}
	s.edit = newLogFields(def)
	s.applied = ui.NewSignal(def)
	s.lanesWidth = ui.NewMemo(func() float32 {
		if rows := s.data.Get().rows; rows != nil {
			return graphWidth(rows)
		}
		return 0
	})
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
	f := s.applied.Get()
	return f.text != "" || f.author != "" || f.path != "" || f.branch != s.defaultBranch()
}

func (s *logState) showsGraph() bool {
	f := s.applied.Get()
	return s.fixedPath == "" && f.text == "" && f.author == "" && f.path == ""
}

func (s *logState) options(skip int) git.LogOptions {
	f := s.applied.Get()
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
	s.data.Set(logData{})
	s.done.Set(false)
	s.err.Set(nil)
	s.loading.Set(false)
	s.logged, s.pinned = 0, ""
	s.selected.Set("")
	s.details.reset()
	s.loadPage()
}

func (s *logState) loadPage() {
	g := s.g
	if s.loading.Peek() || s.done.Peek() || !g.ready() {
		return
	}
	s.loading.Set(true)
	gen, skip, r, text := s.gen, s.logged, g.repo, s.applied.Get().text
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
			s.loading.Set(false)
			if err != nil {
				s.err.Set(err)
				return
			}
			s.err.Set(nil)
			s.logged += logged
			if skip == 0 {
				s.pinned = pinned
			} else if s.pinned != "" {
				page = slices.DeleteFunc(page, func(c git.Commit) bool { return c.OID == s.pinned })
			}
			commits := append(slices.Clone(s.data.Peek().commits), page...)
			s.done.Set(!full)
			var rows []git.GraphRow
			if s.showsGraph() {
				rows = git.Lanes(commits)
			}
			s.data.Set(logData{commits: commits, rows: rows})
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
	if f := s.edit.peek(); f != s.applied.Peek() {
		s.applied.Set(f)
		s.reload()
	}
}

func (s *logState) resetFilters() {
	s.edit.set(logFilter{branch: s.defaultBranch()})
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
	for i, c := range s.data.Peek().commits {
		if strings.HasPrefix(c.OID, s.focus) {
			s.selected.Set(c.OID)
			s.focus = ""
			s.scrollTo(c.OID, i, style.Center)
			return
		}
	}
	if s.done.Peek() || s.focusPages >= focusPageLimit {
		s.g.h.Notify("Commit " + shortHash(s.focus) + " is not in the loaded log.")
		s.focus = ""
		return
	}
	s.focusPages++
	s.loadPage()
}

func (s *logState) scrollTo(oid string, i int, align style.Alignment) {
	if s.list == nil {
		s.reveal = oid
		return
	}
	s.list.ScrollTo(i, align)
}

func (s *logState) commitByOID(oid string) (git.Commit, bool) {
	if oid == "" {
		return git.Commit{}, false
	}
	for _, c := range s.data.Peek().commits {
		if c.OID == oid {
			return c, true
		}
	}
	return git.Commit{}, false
}

func (s *logState) selectedCommit() (git.Commit, bool) {
	return s.commitByOID(s.selected.Peek())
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
		g.gate(g.log.view)
	})
}

func (s *logState) view() {
	if !s.started {
		s.started = true
		ui.Current().Post(s.reload)
	}
	ui.Watch(s.selected.Get, func(oid, _ string) {
		if cm, ok := s.commitByOID(oid); ok && s.details.oid != oid {
			s.loadDetails(cm)
		}
	})
	s.filterBar()
	ui.SplitPercent(s.split, s.listView, s.detailsView).Reset(defaultLogSplit).Style(style.Grow(1), style.Width(style.Fill), style.MinHeight(0))
}

func (s *logState) filterBar() {
	sizedToolbarRow("Log Filters", token.ViewTitleHeight.Px()-token.BorderWidth.Px(), func() {
		filterField := func(label, placeholder, id string, value *ui.Signal[string]) {
			ui.Row().Style(style.Grow(1), style.Basis(0), style.MinWidth(0), style.MaxWidth(token.FieldWidthSmall.Px())).Role(ui.RoleGroup).Label(label + " Field").Children(func() {
				field.TextInput(label, value, field.InputOptions{Placeholder: placeholder, ID: id}).OnChange(s.scheduleApply)
			})
		}
		filterField("Filter by Text", "Text or hash", "text", s.edit.text)
		action.SelectButton(branchLabel, s.edit.branch.Get, action.SelectOptions{ID: "branch"}).
			Style(style.Grow(1), style.Basis(0), style.MinWidth(0), style.MaxWidth(token.FieldWidthSmall.Px())).
			OnClick(func() { s.g.openBranchPicker(branchLabel, s.filterBranch, allBranches, currentBranch) })
		filterField("Filter by User", "User", "author", s.edit.author)
		if s.fixedPath == "" {
			filterField("Filter by Path", "Path", "path", s.edit.path)
		}
		ui.Show(func() bool { return s.edit.value() != logFilter{branch: s.defaultBranch()} }, func() {
			iconButton("Reset Filters", icons.Close, nil, s.resetFilters)
		})
		design.Spacer()
		ui.Show(s.loading, func() { feedback.Spinner("Loading commits") })
		secondary(func() string { return commitCount(len(s.data.Get().commits), s.done.Get()) }).Style(style.SingleLine(true), style.NoShrink(true))
		iconButton("Refresh Log", icons.Refresh, nil, s.reload)
	})
}

func (s *logState) filterBranch(ref string) {
	s.edit.branch.Set(ref)
	s.applyFilter()
}

func (g *Git) remoteSet() map[string]bool {
	set := map[string]bool{}
	for _, r := range g.remoteList() {
		set[r.Name] = true
	}
	return set
}

func (s *logState) kind() logKind {
	n, err, loading, done := len(s.data.Get().commits), s.err.Get(), s.loading.Get(), s.done.Get()
	switch {
	case n == 0 && err != nil:
		return logFailed
	case n == 0 && (loading || !done):
		return logLoading
	case n == 0 && s.filtered():
		return logNoMatch
	case n == 0:
		return logEmpty
	}
	return logShown
}

func (s *logState) listView() {
	ui.DynamicOn(s.kind, func(k logKind) {
		switch k {
		case logFailed:
			errorState("Cannot load the log", s.err.Peek(), s.reload)
		case logLoading:
			s.skeleton("Loading commits")
		case logNoMatch:
			emptyState("No matching results", "Change or reset the filters.")
		case logEmpty:
			emptyState("No commits yet", "Commit your changes to start the history.")
		default:
			s.commitList()
		}
	})
}

func (s *logState) entries() []logEntry {
	data, remotes, gw := s.data.Get(), s.g.remoteSet(), s.lanesWidth.Get()
	out := make([]logEntry, len(data.commits))
	for i, cm := range data.commits {
		e := logEntry{commit: cm, width: gw, refs: len(refBadges(cm.Refs, remotes)), remotes: remotes}
		if i < len(data.rows) {
			e.lane = data.rows[i]
		}
		out[i] = e
	}
	return out
}

func logEntryKey(e logEntry) string { return e.commit.OID }

func (s *logState) rowLabel(e logEntry) string {
	return commitAccessName(e.commit, e.remotes, ui.Current().Now())
}

func (s *logState) commitList() {
	var l *ui.ListElement[logEntry, string]
	focused := func() bool { return l.FocusWithin() }
	ui.Column().Style(style.Width(style.Fill), style.Height(style.Fill)).Children(func() {
		s.columnHeader()
		l = ui.List(s.entries, logEntryKey, func(e logEntry, r ui.ListRow) {
			active := func() bool { return r.Selected() && focused() }
			list.Row(list.State{Row: r, Focused: focused, Width: s.listWidth.Get}, s.item(e, active))
		}).Select(s.selected).SelectionColor(style.Transparent).RowHeight(token.RowHeight.Px()).OnWidth(s.listWidth.Set).
			RowLabel(s.rowLabel).NearEnd(logNearEnd).EndReached(func(int) { s.loadPage() }).OnActivate(func(e logEntry) { s.open(e.commit) }).
			Style(style.Grow(1), style.Width(style.Fill), style.MinHeight(0), style.Background(style.Transparent)).Label("Commits")
		l.OnKey(func(k ui.KeyEvent) bool {
			cm, ok := s.selectedCommit()
			return ok && copyRevisionShortcut(k, cm)
		})
		s.list = l
		ui.OnCleanup(func() { s.list = nil })
		if oid := s.reveal; oid != "" {
			s.reveal = ""
			if i := slices.IndexFunc(s.data.Peek().commits, func(c git.Commit) bool { return c.OID == oid }); i >= 0 {
				l.ScrollTo(i, style.Center)
			}
		}
		ui.Watch(s.focusList.Get, func(on, _ bool) {
			if on {
				l.AutoFocus()
				s.focusList.Set(false)
			}
		})
		ui.Show(func() bool { return s.err.Get() != nil }, func() {
			ui.Row().Style(style.Width(style.Fill), style.Padding(token.GapStack.Px(), token.PadView.Px()), style.Gap(token.GapControl.Px()), style.Align(style.Center)).Children(func() {
				errorText(func() string {
					if err := s.err.Get(); err != nil {
						return err.Error()
					}
					return ""
				}).Style(style.Grow(1), style.Shrink(1), style.MinWidth(0))
				ghshared.SmallButton("Retry", nil).OnClick(func() {
					s.err.Set(nil)
					s.loadPage()
				})
			})
		})
	})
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
	return s.listWidth.Get() - 2*token.PadRow.Px() - gw - token.GapRowIcon.Px()
}

func authorWidth() float32 { return token.ColumnMedium.Px() + token.ColumnSmall.Px()/half }

func tagSlot() float32 { return authorWidth() + token.GapInline.Px() }

func subjectMin() float32 { return 2 * token.ColumnMedium.Px() }

func (s *logState) widths() logWidths {
	if s.g == nil {
		return logWidths{}
	}
	return s.g.columns.Get()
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
	if s.listWidth.Get() == 0 {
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

func (s *logState) item(e logEntry, active func() bool) list.Item {
	cm := e.commit
	merge := len(cm.Parents) > 1
	p := token.Of()
	return list.Item{
		Label: cm.Subject,
		Leading: func() {
			if e.width == 0 {
				return
			}
			ui.Box().Style(style.Width(e.width), style.Height(token.RowHeight.Px()), style.NoShrink(true)).AccessHidden(true).Draw(func(pt *ui.Painter, r ui.Rect) {
				drawGraphRow(pt, r, p, p.Layer.Panel, e.lane, merge)
			})
		},
		Content: func() { s.rowContent(e, active) },
		Menu:    func(m *ui.Menu) { s.commitMenu(m, cm) },
	}
}

func (s *logState) rowContent(e logEntry, active func() bool) {
	c := ui.Current()
	p := token.Of()
	cm := e.commit
	idle := p.Text.Primary
	if len(cm.Parents) > 1 {
		idle = p.Git.Ignored
	}
	color := func() style.Color {
		if active() {
			return p.List.ActiveSelectionText
		}
		return idle
	}
	muted := list.SecondaryColor(p, active)
	fit := func() logColumns {
		cols := s.columns(e.width, e.refs)
		cols.slack = 0
		return cols
	}
	cell := func(text string, col logColumn) {
		token.TextLabel.Apply(ui.Text(text)).Style(style.TextColor(muted), style.SingleLine(true), style.Width(func() float32 { return s.widths().of(col) }), style.Shrink(0))
	}
	maxWidth := style.Dynamic(func() style.Attr {
		if room := s.rowRoom(e.width); s.listWidth.Get() > 0 && room > 0 {
			return style.MaxWidth(float32(math.Floor(float64(room))))
		}
		return style.Attr{}
	})
	ui.Row().Style(style.Grow(1), style.MinWidth(0), style.Gap(columnGap()), style.Align(style.Center), maxWidth).Children(func() {
		token.TextBody.Apply(ui.Text(cm.Subject)).Style(style.TextColor(color), style.SingleLine(true), style.Grow(1), style.Shrink(1), style.MinWidth(0)).AccessHidden(true)
		ui.DynamicOn(fit, func(cols logColumns) {
			if cols.tags > 0 {
				ui.Row().Style(style.Gap(token.GapInline.Px()), style.Align(style.Center), style.NoShrink(true)).Children(func() { refTags(cm.Refs, e.remotes, cols.tags) })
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
	})
}

func (s *logState) skeleton(label string) {
	commits := placeholderCommits(ui.Current().Now())
	graph := git.Lanes(commits)
	gw := graphWidth(graph)
	el := list.Skeleton(label, len(commits), func(i int) list.Item {
		return s.item(logEntry{commit: commits[i], lane: graph[i], width: gw}, func() bool { return false })
	})
	size := el.Size()
	ui.Watch(func() float32 { return size.Get().Width }, func(w, _ float32) { s.listWidth.Set(w) })
}
