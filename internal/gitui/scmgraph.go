package gitui

import (
	"errors"
	"fmt"
	"maps"
	"slices"
	"strconv"
	"strings"

	"github.com/ZerGo0/editor/internal/applog"
	"github.com/ZerGo0/editor/internal/design/action"
	"github.com/ZerGo0/editor/internal/design/badge"
	"github.com/ZerGo0/editor/internal/design/feedback"
	"github.com/ZerGo0/editor/internal/design/list"
	"github.com/ZerGo0/editor/internal/design/token"
	"github.com/ZerGo0/editor/internal/git"
	"github.com/ZerGo0/editor/internal/icons"
	"github.com/egoist/mygo/style"
	"github.com/egoist/mygo/ui"
)

const (
	graphAuto          = ""
	graphNearEnd       = 40
	graphOutdatedLabel = "Refresh Graph (Outdated)"
	fileRowLoading     = -1
	commitRow          = -2
)

type graphFiles struct {
	files   []git.ChangedFile
	loading bool
	err     error
}

type graphData struct {
	commits []git.Commit
	rows    []git.GraphRow
}

type graphEntry struct {
	key     string
	commit  git.Commit
	file    int
	changed git.ChangedFile
	failure string
	lane    git.GraphRow
	width   float32
	open    bool
	pills   []list.Pill
}

type graphKind int

const (
	graphLoading graphKind = iota
	graphFailed
	graphEmpty
	graphShown
)

type graphState struct {
	started  bool
	filter   string
	gen      int
	reset    bool
	data     *ui.Signal[graphData]
	incoming *ui.Signal[map[string]bool]
	outgoing *ui.Signal[map[string]bool]
	loading  *ui.Signal[bool]
	done     *ui.Signal[bool]
	err      *ui.Signal[error]
	expanded *ui.Signal[map[string]graphFiles]
	upstream *ui.Signal[string]
	outdated *ui.Signal[bool]
	cursor   *ui.Signal[string]
	list     *ui.ListElement[graphEntry, string]
}

func newGraphState() graphState {
	return graphState{
		data:     ui.NewSignalFunc(graphData{}, nil),
		incoming: ui.NewSignalFunc[map[string]bool](nil, nil),
		outgoing: ui.NewSignalFunc[map[string]bool](nil, nil),
		loading:  ui.NewSignal(false),
		done:     ui.NewSignal(false),
		err:      ui.NewSignalFunc[error](nil, nil),
		expanded: ui.NewSignalFunc(map[string]graphFiles{}, nil),
		upstream: ui.NewSignal(""),
		outdated: ui.NewSignal(false),
		cursor:   ui.NewSignal(""),
	}
}

func (g *Git) graphOptions(skip int) git.LogOptions {
	s := &g.graph
	o := git.LogOptions{Max: g.logPageSize(), Skip: skip}
	switch s.filter {
	case allBranches:
		o.All = true
	case graphAuto:
		o.Revs = []string{headRev}
		if upstream := s.upstream.Peek(); upstream != "" {
			o.Revs = append(o.Revs, upstream)
		}
	case currentBranch:
		o.Revs = []string{headRev}
	default:
		o.Revs = []string{s.filter}
	}
	return o
}

func (g *Git) reloadGraph() {
	s := &g.graph
	s.gen++
	s.reset = true
	s.outdated.Set(false)
	s.done.Set(false)
	s.err.Set(nil)
	s.loading.Set(false)
	s.expanded.Set(map[string]graphFiles{})
	s.cursor.Set("")
	if st := g.status(); st != nil {
		s.upstream.Set(st.Upstream)
	}
	g.loadGraphPage()
}

func (g *Git) loadGraphPage() {
	s := &g.graph
	if s.loading.Peek() || s.done.Peek() || !g.ready() {
		return
	}
	s.loading.Set(true)
	skip := len(s.data.Peek().commits)
	if s.reset {
		skip = 0
	}
	gen, r := s.gen, g.repo
	opts := g.graphOptions(skip)
	if skip == 0 {
		applog.Go(func() {
			in, out := syncSets(g, r)
			g.post(func() {
				if gen == s.gen {
					s.incoming.Set(in)
					s.outgoing.Set(out)
				}
			})
		})
	}
	applog.Go(func() {
		page, err := r.Log(g.ctx, opts)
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
			commits := s.data.Peek().commits
			if s.reset {
				commits, s.reset = page, false
				if s.list != nil {
					s.list.ScrollTo(0, style.Start)
				}
			} else {
				commits = slices.Concat(commits, page)
			}
			s.done.Set(len(page) < opts.Max)
			s.data.Set(graphData{commits: commits, rows: git.Lanes(commits)})
		})
	})
}

func syncSets(g *Git, r repo) (in, out map[string]bool) {
	toSet := func(commits []git.Commit, err error) map[string]bool {
		if err != nil {
			return nil
		}
		set := map[string]bool{}
		for _, c := range commits {
			set[c.OID] = true
		}
		return set
	}
	incoming, err := r.IncomingCommits(g.ctx)
	if errors.Is(err, git.ErrNoUpstream) {
		return nil, nil
	}
	return toSet(incoming, err), toSet(r.OutgoingCommits(g.ctx))
}

func (g *Git) reloadGraphQuietly() {
	s := &g.graph
	if s.list != nil {
		if first, _ := s.list.Visible(); first > 0 {
			s.outdated.Set(true)
			return
		}
	}
	g.reloadGraph()
}

func (g *Git) graphEntries() []graphEntry {
	s := &g.graph
	data := s.data.Get()
	expanded := s.expanded.Get()
	remotes := g.remoteSet()
	gw := graphWidth(data.rows)
	out := make([]graphEntry, 0, len(data.commits))
	for i, cm := range data.commits {
		var lane git.GraphRow
		if i < len(data.rows) {
			lane = data.rows[i]
		}
		f, open := expanded[cm.OID]
		out = append(out, graphEntry{key: cm.OID, commit: cm, file: commitRow, lane: lane, width: gw, open: open, pills: g.graphPills(cm, remotes)})
		switch {
		case !open:
		case f.loading || f.err != nil:
			e := graphEntry{key: fmt.Sprintf("%s:%d", cm.OID, fileRowLoading), commit: cm, file: fileRowLoading, lane: lane, width: gw}
			if f.err != nil {
				e.failure = f.err.Error()
			}
			out = append(out, e)
		default:
			for j, file := range f.files {
				out = append(out, graphEntry{key: fmt.Sprintf("%s:%d", cm.OID, j), commit: cm, file: j, changed: file, lane: lane, width: gw})
			}
		}
	}
	return out
}

func graphEntryKey(e graphEntry) string { return e.key }

func (g *Git) toggleCommitFiles(cm git.Commit) {
	s := &g.graph
	open := s.expanded.Peek()
	if _, ok := open[cm.OID]; ok {
		next := maps.Clone(open)
		delete(next, cm.OID)
		s.expanded.Set(next)
		return
	}
	s.expanded.Set(withFiles(open, cm.OID, graphFiles{loading: true}))
	gen, r := s.gen, g.repo
	applog.Go(func() {
		files, err := r.CommitFiles(g.ctx, cm.OID)
		g.post(func() {
			if gen != s.gen {
				return
			}
			if cur := s.expanded.Peek(); cur[cm.OID].loading {
				s.expanded.Set(withFiles(cur, cm.OID, graphFiles{files: files, err: err}))
			}
		})
	})
}

func withFiles(m map[string]graphFiles, oid string, f graphFiles) map[string]graphFiles {
	next := maps.Clone(m)
	if next == nil {
		next = map[string]graphFiles{}
	}
	next[oid] = f
	return next
}

func (g *Git) graphKind() graphKind {
	s := &g.graph
	if g.status() == nil {
		return graphLoading
	}
	n, err, done := len(s.data.Get().commits), s.err.Get(), s.done.Get()
	switch {
	case n == 0 && err != nil:
		return graphFailed
	case n == 0 && !done:
		return graphLoading
	case n == 0:
		return graphEmpty
	}
	return graphShown
}

func (g *Git) graphPane() {
	s := &g.graph
	ui.Watch(func() bool { return g.status() != nil }, func(ready, _ bool) {
		if ready && !s.started {
			s.started = true
			g.reloadGraph()
		}
	})
	ui.DynamicOn(g.graphKind, func(k graphKind) {
		switch k {
		case graphLoading:
			g.graphSkeleton()
		case graphFailed:
			errorState("Cannot load the graph", s.err.Peek(), g.reloadGraph)
		case graphEmpty:
			emptyState("No commits yet", "Commit your changes to start the history.")
		default:
			g.graphList()
		}
	})
}

func (g *Git) graphList() {
	s := &g.graph
	width := ui.NewSignal[float32](0)
	var l *ui.ListElement[graphEntry, string]
	l = ui.List(g.graphEntries, graphEntryKey, func(e graphEntry, r ui.ListRow) {
		st := list.State{Row: r, Focused: func() bool { return l.FocusWithin() }, Width: width.Get}
		if e.file != commitRow {
			list.Row(st, g.graphFileItem(e))
			return
		}
		el := list.Row(st, g.graphCommitItem(e))
		feedback.HoverCard(el, e.commit.Subject, func() { g.commitCard(e.commit, g.remoteSet()) })
	}).Select(s.cursor).SelectionColor(style.Transparent).RowHeight(token.RowHeight.Px()).OnWidth(width.Set).
		RowLabel(g.graphLabel).NearEnd(graphNearEnd).EndReached(func(int) { g.loadGraphPage() }).
		Style(style.Grow(1), style.Width(style.Fill), style.MinHeight(0), style.Background(style.Transparent)).Label("Graph")
	s.list = l
	ui.OnCleanup(func() { s.list = nil })
	l.OnKey(g.graphKey)
}

func (g *Git) graphKey(k ui.KeyEvent) bool {
	s := &g.graph
	key := s.cursor.Peek()
	for _, e := range g.graphEntries() {
		if e.key != key {
			continue
		}
		isFile := e.file >= 0
		switch {
		case keyIs(k, 0, ui.KeyEnter) && isFile:
			g.openDiffWith(commitSource(e.commit, e.changed), false, true)
			return true
		case keyIs(k, 0, ui.KeyEnter) && e.file == commitRow:
			g.toggleCommitFiles(e.commit)
			return true
		case isFile && g.commitFileKeys(k, e.commit, e.changed):
			return true
		}
		return copyRevisionShortcut(k, e.commit)
	}
	return false
}

func (g *Git) graphLabel(e graphEntry) string {
	if e.file == commitRow {
		return commitAccessName(e.commit, g.remoteSet(), ui.Current().Now())
	}
	if e.file >= 0 {
		return e.changed.Path
	}
	return "Loading files"
}

func graphLanes(row git.GraphRow, gw float32, merge, through bool) {
	p := token.Of()
	bg := p.Layer.SideBar
	ui.Box().Style(style.Width(gw), style.Height(token.RowHeight.Px()), style.NoShrink(true)).AccessHidden(true).Draw(func(pt *ui.Painter, r ui.Rect) {
		if through {
			drawGraphContinue(pt, r, p, row)
			return
		}
		drawGraphRow(pt, r, p, bg, row, merge)
	})
}

func (g *Git) graphCommitItem(e graphEntry) list.Item {
	cm := e.commit
	return list.Item{
		Label:        cm.Subject,
		Description:  cm.Author,
		Muted:        len(cm.Parents) > 1,
		Open:         e.open,
		Pills:        e.pills,
		LeadingWidth: e.width,
		Leading:      func() { graphLanes(e.lane, e.width, len(cm.Parents) > 1, false) },
		Menu:         func(m *ui.Menu) { g.graphCommitMenu(m, cm) },
		OnClick:      func() { g.toggleCommitFiles(cm) },
		OnDoubleClick: func() {
			g.openCommitTab(cm)
		},
	}
}

func (g *Git) graphPills(cm git.Commit, remotes map[string]bool) []list.Pill {
	var pills []list.Pill
	switch {
	case g.graph.incoming.Get()[cm.OID]:
		pills = append(pills, list.Pill{Icon: icons.Pull, Tone: token.ToneInfo, Tooltip: "Incoming commit"})
	case g.graph.outgoing.Get()[cm.OID]:
		pills = append(pills, list.Pill{Icon: icons.Push, Tone: token.ToneSuccess, Tooltip: "Outgoing commit"})
	}
	upstream := g.graph.upstream.Get()
	if len(cm.Refs) == 0 {
		return pills
	}
	named := false
	byKind := map[refKind][]string{}
	var kinds []refKind
	for _, b := range refBadges(cm.Refs, remotes) {
		if b.kind != refHead && (b.kind != refRemote || b.name != upstream) {
			continue
		}
		tone, icon := refTone(b.kind)
		if !named {
			named = true
			pills = append(pills, list.Pill{Text: b.name, Icon: icon, Tone: tone, Tooltip: b.name})
			continue
		}
		if len(byKind[b.kind]) == 0 {
			kinds = append(kinds, b.kind)
		}
		byKind[b.kind] = append(byKind[b.kind], b.name)
	}
	for _, k := range kinds {
		tone, icon := refTone(k)
		names := byKind[k]
		count := ""
		if len(names) > 1 {
			count = strconv.Itoa(len(names))
		}
		pills = append(pills, list.Pill{Text: count, Short: count, Icon: icon, Tone: tone, Tooltip: strings.Join(names, ", ")})
	}
	return pills
}

func refTone(k refKind) (token.Tone, *ui.SVG) {
	switch k {
	case refHead:
		return token.ToneInfo, icons.Check
	case refLocal:
		return token.ToneSuccess, icons.GitBranch
	case refRemote:
		return token.ToneNeutral, icons.Github
	}
	return token.ToneWarning, icons.Tag
}

func refTags(refs []string, remotes map[string]bool, limit int) {
	badges := refBadges(refs, remotes)
	for j, b := range badges {
		if limit > 0 && j == limit {
			wholeTag(fmt.Sprintf("+%d", len(badges)-limit), badge.TagOptions{Tooltip: refNames(badges[limit:])})
			return
		}
		tone, icon := refTone(b.kind)
		wholeTag(refLabel(b.name), badge.TagOptions{Tone: tone, Icon: icon, Tooltip: b.name})
	}
}

func refNames(badges []refBadge) string {
	names := make([]string, len(badges))
	for i, b := range badges {
		names[i] = b.name
	}
	return strings.Join(names, ", ")
}

func (g *Git) commitCard(cm git.Commit, remotes map[string]bool) {
	c := ui.Current()
	p := token.Of()
	token.TextStrong.Apply(ui.Text(cm.Subject)).Style(style.TextColor(p.Text.Primary), style.Wrap(true))
	if body := strings.TrimSpace(cm.Body); body != "" {
		paragraph(body)
	}
	secondary(fmt.Sprintf("%s <%s>", cm.Author, cm.AuthorEmail)).Style(style.Wrap(true))
	secondary(formatTime(cm.AuthorTime, c.Now()) + " \u2022 " + shortHash(cm.OID))
	if len(cm.Refs) > 0 {
		ui.Row().Style(style.Gap(token.GapInline.Px()), style.Wrap(true)).Children(func() { refTags(cm.Refs, remotes, 0) })
	}
	switch {
	case g.graph.incoming.Peek()[cm.OID]:
		secondary("Incoming: on the upstream, not in your branch yet.")
	case g.graph.outgoing.Peek()[cm.OID]:
		secondary("Outgoing: in your branch, not pushed yet.")
	}
}

func (g *Git) graphFileItem(e graphEntry) list.Item {
	lanes := func() { graphLanes(e.lane, e.width, false, true) }
	if e.file < 0 {
		it := list.Item{Label: "Loading files", Muted: true, Leading: lanes}
		if e.failure != "" {
			it.Label, it.Tone = e.failure, token.ToneError
		}
		return it
	}
	cm, file := e.commit, e.changed
	name, dir := splitPath(file.Path)
	src := commitSource(cm, file)
	return list.Item{
		Label:       name,
		Description: dir,
		Git:         gitStatus(file.Status),
		Strike:      file.Status == codeDeleted,
		Tooltip:     file.Path + " \u2022 " + statusName(file.Status),
		Leading: func() {
			lanes()
			ui.Box().Style(style.Width(token.IndentStep.Px()), style.NoShrink(true))
			icons.FileIcon(name, false, false, token.IconSize.Px())
		},
		Menu:          func(m *ui.Menu) { g.commitFileMenu(m, cm, file) },
		OnClick:       func() { g.openDiffWith(src, true, false) },
		OnDoubleClick: func() { g.openDiffWith(src, false, true) },
	}
}

func (g *Git) graphCommitMenu(m *ui.Menu, cm git.Commit) {
	m.Item("Open Changes").OnClick(func() {
		g.openCommitTab(cm)
	})
	m.Separator()
	g.commitActions(m, cm)
	m.Separator()
	m.Item("Show in Git Log").OnClick(func() {
		g.ShowCommit(cm.OID)
	})
}

func (g *Git) graphActions() {
	iconButton("Fetch", icons.Fetch, g.isBusy, g.fetch)
	iconButton("Pull", icons.Pull, g.isBusy, g.pull)
	iconButton("Push", icons.Push, g.isBusy, g.pushCurrent)
	ui.DynamicOn(g.graph.outdated.Get, func(outdated bool) {
		label := "Refresh Graph"
		if outdated {
			label = graphOutdatedLabel
		}
		iconButton(label, icons.Refresh, g.graph.loading.Get, g.reloadGraph)
	})
	action.MenuIconButton(icons.More, "Graph Actions", action.IconOptions{}, g.graphMenu)
}

func (g *Git) graphMenu(m *ui.Menu) {
	m.Submenu("Show Branches", func(m *ui.Menu) {
		choices := append([]string{graphAuto, allBranches, currentBranch}, g.branchNames()...)
		for _, b := range choices {
			label := b
			if b == graphAuto {
				label = "Auto (Current and Upstream)"
			}
			m.Item(label).Checked(g.graph.filter == b).OnClick(func() {
				if g.graph.filter != b {
					g.graph.filter = b
					g.reloadGraph()
				}
			})
		}
	})
	m.Separator()
	m.Item("Show Git Log").OnClick(func() {
		g.showLog()
	})
}

func (g *Git) branchNames() []string {
	var out []string
	for _, b := range g.branchList() {
		if !strings.HasSuffix(b.Name, "/HEAD") {
			out = append(out, b.Name)
		}
	}
	return out
}
