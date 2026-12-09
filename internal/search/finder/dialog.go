package finder

import (
	"context"
	"slices"
	"strconv"
	"strings"

	"github.com/ZerGo0/editor/internal/applog"
	"github.com/ZerGo0/editor/internal/design/picker"
	"github.com/ZerGo0/editor/internal/design/token"
	"github.com/ZerGo0/editor/internal/search/everywhere"
	"github.com/ZerGo0/editor/internal/search/textsearch"
	"github.com/egoist/mygo/ui"
)

const (
	allSectionLimit  = 5
	recentLimit      = 8
	recentFetchLimit = 50
	filesLimit       = 50
	actionsLimit     = 2000
	symbolsLimit     = 50
	textRowLimit     = 500
	allTextLimit     = 100
	minAllText       = 2
)

const (
	prefixActions       = ">"
	prefixEditorSymbols = "@"
	prefixSymbols       = "#"
	prefixLine          = ":"
	prefixText          = "%"
	prefixHelp          = "?"
)

var modePrefixes = []string{prefixActions, prefixEditorSymbols, prefixSymbols, prefixLine, prefixText, prefixHelp}

const (
	groupRecentFiles    = "Recent Files"
	groupFiles          = "Files"
	groupActions        = "Actions"
	groupText           = "Text"
	groupRecentlyOpened = "Recent"
	groupFileResults    = "File Results"
	groupRecentlyUsed   = "Recently Used"
	groupOtherCommands  = "Other Commands"
)

type Dialog struct {
	env       Env
	st        options
	open      *ui.Signal[bool]
	tab       *ui.Signal[int]
	results   *picker.ResultsState
	rows      []picker.Row
	entries   []entry
	rowEntry  []int
	composed  *ui.Signal[int]
	quick     []entry
	text      textRun
	shown     int
	matchRows int
	gen       int
	cancel    context.CancelFunc
	loading   *ui.Signal[bool]
	searched  string
	resultsOf string
	showBusy  *ui.Signal[bool]
	moved     bool
	deferred  deferredAccept
	field     *ui.Signal[ui.Element]
	withField ui.Element
	preview   preview
	types     []fileType
	typesFor  int
	pal       *token.Palette
	confirm   *ui.Signal[bool]
	replacing *ui.Signal[bool]
	focusWith bool
	selectAll bool
	replCache replacementCache
}

func NewDialog(env Env) *Dialog {
	return &Dialog{env: env, st: newOptions(), open: ui.NewSignal(false), tab: ui.NewSignal(int(TabAll)), results: picker.NewResultsState(),
		composed: ui.NewSignal(0), text: textRun{env: env, rev: ui.NewSignal(0)}, loading: ui.NewSignal(false), showBusy: ui.NewSignal(false),
		field: ui.NewSignal(ui.Element{}).OwnedWrite(), preview: newPreview(env), confirm: ui.NewSignal(false), replacing: ui.NewSignal(false)}
}

func (d *Dialog) IsOpen() bool { return d.open.Get() }

func (d *Dialog) Tab() Tab { return Tab(d.tab.Get()) }

func (d *Dialog) Query() string { return d.st.query.Get() }

func (d *Dialog) Snapshot() State {
	st := d.st.state()
	st.Tab = Tab(d.tab.Peek()).String()
	return st
}

func (d *Dialog) Restore(st State) {
	d.st.set(st)
	d.tab.Set(int(parseTab(st.Tab)))
}

func (d *Dialog) Open(tab Tab, seed string) {
	d.show(tab, seed, !slices.Contains(modePrefixes, seed))
}

func (d *Dialog) show(tab Tab, seed string, selectAll bool) {
	d.selectAll, d.moved = selectAll, false
	d.tab.Set(int(tab))
	if seed != "" {
		d.st.query.Set(seed)
	}
	d.applyPrefix()
	d.refresh()
	d.open.Set(true)
}

func (d *Dialog) OpenReplace(seed string) {
	shown := d.withField.Valid()
	d.focusWith = !shown
	d.st.showReplace.Set(true)
	d.show(TabText, seed, false)
	if shown {
		d.withField.Focus()
	}
}

func (d *Dialog) Close() {
	if d.open.Peek() && d.Tab() == TabText {
		d.st.history.Add(d.st.query.Peek())
	}
	d.stopSearch()
	d.loading.Set(false)
	d.deferred = deferredAccept{}
	d.text.reset()
	d.preview.clear()
	d.quick, d.entries, d.rows, d.rowEntry = nil, nil, nil, nil
	d.resultsOf = ""
	d.results.Reset(nil)
	d.composed.Set(d.composed.Peek() + 1)
	d.confirm.Set(false)
	d.open.Set(false)
}

func (d *Dialog) stopSearch() {
	d.gen++
	if d.cancel != nil {
		d.cancel()
		d.cancel = nil
	}
	d.text.stop()
}

func (d *Dialog) setTab(t Tab) {
	if t < 0 || t >= tabCount || t == d.Tab() {
		return
	}
	d.tab.Set(int(t))
	d.moved = false
	d.applyPrefix()
	d.refresh()
}

func (d *Dialog) cycleTab(delta int) {
	d.setTab((d.Tab() + Tab(delta) + tabCount) % tabCount)
}

func (d *Dialog) applyPrefix() {
	if d.Tab() != TabFiles {
		return
	}
	q := d.st.query.Peek()
	switch {
	case strings.HasPrefix(q, prefixActions):
		d.st.query.Set(strings.TrimLeft(strings.TrimPrefix(q, prefixActions), " "))
		d.tab.Set(int(TabActions))
	case strings.HasPrefix(q, prefixText):
		d.st.query.Set(strings.TrimPrefix(q, prefixText))
		d.tab.Set(int(TabText))
	}
}

func (d *Dialog) queryChanged() {
	d.moved = false
	d.applyPrefix()
	d.refresh()
}

type deferredAccept struct {
	on, side bool
}

type searchInputs struct {
	tab Tab
	key string
}

func (d *Dialog) inputs() searchInputs {
	return searchInputs{tab: d.Tab(), key: d.searchKey()}
}

func (d *Dialog) inputsChanged(v, prev searchInputs) {
	if v.tab != prev.tab {
		d.moved = false
		d.applyPrefix()
	}
	if d.searchKey() != d.searched {
		d.refresh()
	}
}

func (d *Dialog) IndexChanged() {
	d.text.forget()
	if d.open.Peek() {
		d.refresh()
	}
}

func (d *Dialog) Changed() {
	d.text.forget()
	if d.open.Peek() && d.Tab() != TabActions {
		d.refresh()
	}
}

func (d *Dialog) searchKey() string {
	o := &d.st
	parts := []string{strconv.Itoa(d.tab.Get()), o.query.Get(), strconv.FormatBool(o.matchCase.Get()), strconv.FormatBool(o.wholeWord.Get()),
		strconv.FormatBool(o.regex.Get()), strconv.FormatBool(o.nonProject.Get()), strings.Join(o.fileTypes.Get(), ","), o.mask.Get(), o.scope.Get(), o.directory.Get()}
	return strings.Join(parts, "\x00")
}

func (d *Dialog) filter() everywhere.Filter {
	return everywhere.Filter{Globs: d.activeGlobs(), ProjectOnly: !d.st.nonProject.Peek()}
}

func (d *Dialog) session() *everywhere.Session {
	if d.env.Engine == nil {
		return nil
	}
	s := d.env.Engine.Session()
	s.MarkOpen(d.env.openFiles())
	s.SetFilter(d.filter())
	return s
}

func (d *Dialog) wantsText() bool {
	switch d.Tab() {
	case TabText:
		return true
	case TabAll:
		return len([]rune(strings.TrimSpace(d.st.query.Get()))) >= minAllText
	}
	return false
}

func (d *Dialog) refresh() {
	d.stopSearch()
	d.searched = d.searchKey()
	ctx, cancel := context.WithCancel(context.Background())
	d.cancel = cancel
	gen := d.gen
	if d.wantsText() {
		limit := resultLimit
		if d.Tab() == TabAll {
			limit = allTextLimit
		}
		d.startText(limit)
	} else {
		d.text.reset()
	}
	if d.Tab() == TabText {
		d.loading.Set(false)
		d.compose(d.text.takeRenewed())
		return
	}
	in := d.quickInput()
	sess := d.session()
	d.loading.Set(true)
	applog.Go(func() {
		entries := in.compute(ctx, sess)
		d.env.Host.Update(func() {
			if gen != d.gen {
				return
			}
			d.quick = entries
			d.loading.Set(false)
			d.compose(true)
			if d.deferred.on {
				side := d.deferred.side
				d.deferred = deferredAccept{}
				d.accept(d.results.Selected.Peek(), side)
			}
		})
	})
}

func (d *Dialog) startText(limit int) {
	o := &d.st
	req := textRequest{Pattern: o.query.Peek(), MatchCase: o.matchCase.Peek(), WholeWord: o.wholeWord.Peek(), Regex: o.regex.Peek(),
		Include: d.activeGlobs(), NonProject: o.nonProject.Peek(), Limit: limit}
	if d.Tab() == TabText {
		req.Include = append(req.Include, textsearch.ParseGlobs(o.mask.Peek())...)
		req.Directory = d.directory()
		if o.scope.Peek() == ScopeDirectory && req.Directory == "" {
			d.text.reset()
			return
		}
	}
	d.text.start(req)
}

func (d *Dialog) directory() string {
	if d.st.scope.Peek() == ScopeDirectory {
		return strings.TrimSpace(d.st.directory.Peek())
	}
	return ""
}

func (d *Dialog) awaitingText() bool {
	return d.Tab() == TabText && d.text.fresh && d.text.searching && len(d.entries) > 0
}

func (d *Dialog) compose(renewed bool) {
	d.shown = d.text.version
	if d.awaitingText() {
		return
	}
	entries := d.quick
	switch d.Tab() {
	case TabText:
		entries = d.textEntries(textRowLimit, "")
	case TabAll:
		entries = append(slices.Clone(d.quick), d.textEntries(allSectionLimit, groupText)...)
	}
	d.labelMatches(entries)
	d.matchRows = countMatches(entries)
	d.entries = entries
	d.rows, d.rowEntry = d.rowsOf(entries)
	fresh := renewed && !d.loading.Peek() && d.resultsOf != d.searched
	switch {
	case d.moved:
		d.results.Clamp(d.rows)
	case fresh:
		d.results.Reset(d.rows)
	default:
		d.results.SelectFirst(d.rows)
	}
	if fresh {
		d.resultsOf = d.searched
	}
	d.composed.Set(d.composed.Peek() + 1)
}

func (d *Dialog) textEntries(limit int, group string) []entry {
	var out []entry
fill:
	for _, f := range d.text.files {
		for i, m := range f.Matches {
			if len(out) == limit {
				break fill
			}
			out = append(out, entry{kind: kindMatch, group: group, file: f, match: i, path: f.Path, label: lineLabel(m)})
		}
	}
	extra := d.text.total - len(out)
	switch {
	case extra <= 0:
	case group == "":
		out = append(out, entry{kind: kindHint, label: "Showing the first " + strconv.Itoa(len(out)) + " of " + strconv.Itoa(d.text.total) + " matches"})
	default:
		out = append(out, moreEntry(group, TabText, extra, "match", "matches"))
	}
	return out
}

func countMatches(entries []entry) int {
	n := 0
	for _, e := range entries {
		if e.kind == kindMatch {
			n++
		}
	}
	return n
}

func (d *Dialog) rowsFull() bool {
	limit := textRowLimit
	if d.Tab() == TabAll {
		limit = allSectionLimit
	}
	return d.text.searching && !d.text.fresh && !d.text.renewed && d.matchRows >= limit
}

func moreEntry(group string, tab Tab, n int, one, many string) entry {
	noun := many
	if n == 1 {
		noun = one
	}
	return entry{kind: kindMore, group: group, tab: tab, label: "Show " + strconv.Itoa(n) + " more " + noun, hidden: n}
}
