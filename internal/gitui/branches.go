package gitui

import (
	"fmt"
	"regexp"
	"slices"
	"strings"
	"time"

	"github.com/ZerGo0/editor/internal/applog"
	"github.com/ZerGo0/editor/internal/design/quickinput"
	"github.com/ZerGo0/editor/internal/ghshared"
	"github.com/ZerGo0/editor/internal/git"
	"github.com/ZerGo0/editor/internal/icons"
	"github.com/egoist/mygo/ui"
)

const (
	refHashLength   = 7
	detailSeparator = " \u2022 "
	separatorGroup  = "\u00a0"
	moreActions     = "More Actions"
	noMatches       = "No matching results"
)

var commitHash = regexp.MustCompile("^[0-9a-fA-F]{4,64}$")

type pickItem struct {
	label       string
	description string
	icon        *ui.SVG
	run         func()
}

type popupCommand struct {
	label string
	icon  *ui.SVG
	run   func()
}

type refSpec struct {
	title       string
	placeholder string
	query       refQuery
	withHead    bool
	actionsPage bool
	pinCommands bool
	emptyRow    string
	commands    func(text string) []popupCommand
	pick        func(e branchEntry)
	items       []pickItem
}

type branchesState struct {
	open    *ui.Signal[bool]
	session *ui.Signal[int]
	input   *quickinput.State
	actions *quickinput.State
	page    *ui.Signal[*branchEntry]
	tags    *ui.Signal[[]git.Tag]
	tagsErr *ui.Signal[error]
	loaded  *ui.Signal[bool]
	spec    *ui.Signal[refSpec]
	gen     int
}

type pickPage struct {
	session int
	entry   *branchEntry
}

func newBranchesState() branchesState {
	return branchesState{
		open:    ui.NewSignal(false),
		session: ui.NewSignal(0),
		input:   quickinput.NewState(),
		actions: quickinput.NewState(),
		page:    ui.NewSignal[*branchEntry](nil),
		tags:    ui.NewSignalFunc[[]git.Tag](nil, nil),
		tagsErr: ui.NewSignalFunc[error](nil, nil),
		loaded:  ui.NewSignal(false),
		spec:    ui.NewSignalFunc(refSpec{}, nil),
	}
}

type pickRow struct {
	item quickinput.Item
	run  func()
	more *branchEntry
}

func (g *Git) openBranches() {
	g.openCheckout(false)
}

func (g *Git) openCheckout(detached bool) {
	spec := refSpec{
		title:       checkoutTitle,
		placeholder: "Select a branch or tag to checkout",
		query:       refQuery{kinds: allRefKinds},
		actionsPage: true,
		pick:        func(e branchEntry) { g.checkoutEntry(e, detached) },
	}
	if detached {
		spec.title, spec.placeholder = checkoutDetachedTitle, "Select a branch or enter a commit hash to checkout in detached mode"
		spec.query.kinds = []branchKind{kindLocal, kindRemote}
		spec.actionsPage = false
		spec.commands = g.detachCommands
	} else {
		spec.commands = g.checkoutCommands
	}
	g.openRefs(spec)
}

func (g *Git) checkoutCommands(text string) []popupCommand {
	return []popupCommand{
		{label: "Create new branch...", icon: icons.Plus, run: func() { g.newBranchNamed(text, headRev) }},
		{label: "Create new branch from...", icon: icons.Plus, run: func() { g.pickBranchFrom(text) }},
		{label: "Checkout detached...", icon: icons.Commit, run: func() { g.openCheckout(true) }},
	}
}

func (g *Git) detachCommands(text string) []popupCommand {
	if !commitHash.MatchString(text) {
		return nil
	}
	return []popupCommand{{label: "Checkout " + text, icon: icons.Commit, run: func() { g.checkoutRef(text, true) }}}
}

func (g *Git) openBranchPicker(title string, pick func(ref string), choices ...string) {
	spec := refSpec{title: title, placeholder: title, query: refQuery{kinds: allRefKinds}, pick: func(e branchEntry) { pick(e.name) }}
	if len(choices) > 0 {
		spec.pinCommands = true
		spec.commands = func(text string) []popupCommand {
			var cmds []popupCommand
			for _, i := range matchOrder(text, len(choices), func(i int) string { return choices[i] }) {
				choice := choices[i]
				cmds = append(cmds, popupCommand{label: choice, icon: icons.History, run: func() { pick(choice) }})
			}
			return cmds
		}
	}
	g.openRefs(spec)
}

func (g *Git) openItems(title, placeholder string, items []pickItem) {
	g.openRefs(refSpec{title: title, placeholder: placeholder, items: items})
}

func (g *Git) openRefs(spec refSpec) {
	if !g.ready() {
		return
	}
	s := &g.branches
	s.page.Set(nil)
	s.input.Reset("")
	s.actions.Reset("")
	s.tags.Set(nil)
	s.tagsErr.Set(nil)
	if spec.withHead && g.status() != nil {
		spec.query.head = g.status().OID
	}
	s.spec.Set(spec)
	g.refreshNow()
	needTags := spec.items == nil && slices.Contains(spec.query.kinds, kindTag)
	s.loaded.Set(!needTags)
	if needTags {
		g.loadTags()
	}
	s.session.Set(s.session.Peek() + 1)
	s.open.Set(true)
}

func (g *Git) loadTags() {
	s := &g.branches
	s.gen++
	gen, r := s.gen, g.repo
	applog.Go(func() {
		tags, err := r.Tags(g.ctx)
		g.post(func() {
			if gen == s.gen {
				s.tagsErr.Set(err)
				s.tags.Set(tags)
				s.loaded.Set(true)
			}
		})
	})
}

func (g *Git) currentRefSkip() map[string]bool {
	skip := map[string]bool{}
	if st := g.status(); st != nil {
		if st.Branch != "" {
			skip[st.Branch] = true
		}
		if st.Upstream != "" {
			skip[st.Upstream] = true
		}
	}
	return skip
}

func (g *Git) pickRows() []pickRow {
	c := ui.Current()
	s := &g.branches
	spec, query := s.spec.Get(), s.input.Query.Get()
	text := strings.TrimSpace(query)
	if spec.items != nil {
		var rows []pickRow
		for _, i := range matchOrder(text, len(spec.items), func(i int) string { return spec.items[i].label }) {
			it := spec.items[i]
			rows = append(rows, pickRow{item: quickinput.Item{Label: it.label, Description: it.description, Icon: it.icon}, run: it.run})
		}
		return rows
	}
	var cmds []pickRow
	if spec.commands != nil {
		for _, cmd := range spec.commands(text) {
			cmds = append(cmds, pickRow{item: quickinput.Item{Label: cmd.label, Icon: cmd.icon}, run: cmd.run})
		}
	}
	q := spec.query
	q.text = query
	var picks []pickRow
	group := ""
	for _, e := range buildBranchEntries(g.branchList(), s.tags.Get(), q) {
		if e.header {
			group = e.title
			continue
		}
		picks = append(picks, g.entryRow(spec, e, group, c.Now()))
	}
	if len(picks) == 0 && spec.emptyRow != "" && s.loaded.Get() && text == "" {
		picks = append(picks, pickRow{item: quickinput.Item{Label: spec.emptyRow, Icon: icons.Info}})
	}
	if text == "" || spec.pinCommands {
		return append(cmds, picks...)
	}
	if len(picks) > 0 && len(cmds) > 0 {
		cmds[0].item.Group = separatorGroup
	}
	return append(picks, cmds...)
}

func (g *Git) entryRow(spec refSpec, e branchEntry, group string, now time.Time) pickRow {
	pick := spec.pick
	it := quickinput.Item{Label: e.name, Group: group, Icon: refIcon(e.kind), Description: refDescription(e, now)}
	row := pickRow{item: it, run: func() { pick(e) }}
	if spec.actionsPage && e.kind != kindHead {
		row.item.Action = &quickinput.Action{Icon: icons.More, Label: moreActions}
		row.more = &e
	}
	return row
}

func refIcon(kind branchKind) *ui.SVG {
	switch kind {
	case kindRemote:
		return icons.Github
	case kindTag:
		return icons.Tag
	case kindHead:
		return icons.Commit
	}
	return icons.GitBranch
}

func refDescription(e branchEntry, now time.Time) string {
	hash := refShortHash(e.oid())
	if e.kind == kindHead {
		return hash
	}
	if e.note != "" {
		return e.note
	}
	var parts []string
	when := e.branch.Time
	if e.kind == kindTag {
		when = e.tag.Time
	}
	if e.kind != kindTag && (e.branch.Upstream != "" && !e.branch.Gone) {
		parts = append(parts, fmt.Sprintf("%d\u2193 %d\u2191", e.branch.Behind, e.branch.Ahead))
	}
	if !when.IsZero() {
		parts = append(parts, ghshared.RelativeTime(now, when))
	}
	desc := hash
	switch {
	case len(parts) > 0:
		desc = strings.Join(parts, detailSeparator)
	case e.kind == kindTag:
		desc = "Tag at " + hash
	case e.kind == kindRemote:
		desc = "Remote branch at " + hash
	}
	author, subject := e.branch.Author, e.branch.Subject
	if e.kind == kindTag {
		author, subject = e.tag.Author, e.tag.Subject
	}
	if author != "" && subject != "" {
		desc += detailSeparator + strings.Join([]string{author, hash, subject}, detailSeparator)
	}
	return desc
}

func refShortHash(oid string) string {
	if len(oid) > refHashLength {
		return oid[:refHashLength]
	}
	return oid
}

func (g *Git) branchesPopup() {
	s := &g.branches
	g.closeWhenUnavailable(s.open)
	ui.Show(s.open, func() {
		ui.DynamicOn(func() pickPage { return pickPage{session: s.session.Get(), entry: s.page.Get()} }, func(p pickPage) {
			if p.entry != nil {
				g.branchPage(*p.entry)
				return
			}
			g.refPicker()
		})
	})
}

func (g *Git) refPicker() {
	s := &g.branches
	spec := s.spec.Peek()
	rows := ui.NewMemoFunc(g.pickRows, nil)
	items := func() []quickinput.Item {
		rs := rows.Get()
		items := make([]quickinput.Item, len(rs))
		for i, row := range rs {
			items[i] = row.item
		}
		return items
	}
	quickinput.View(spec.title, s.input, items, quickinput.Options{
		Placeholder: spec.placeholder,
		Busy:        g.isBusy,
		Empty: func() string {
			if err := s.tagsErr.Get(); err != nil {
				return "Cannot load tags: " + err.Error()
			}
			return noMatches
		},
		OnClose: func() { s.open.Set(false) },
		OnAction: func(i int) {
			if rs := rows.Peek(); i >= 0 && i < len(rs) {
				s.actions.Reset("")
				s.page.Set(rs[i].more)
			}
		},
		OnAccept: func(i int, _ bool) {
			rs := rows.Peek()
			if i < 0 || i >= len(rs) {
				return
			}
			s.open.Set(false)
			if run := rs[i].run; run != nil {
				run()
			}
		},
	})
}

func (g *Git) branchPage(e branchEntry) {
	s := &g.branches
	shown := ui.NewMemoFunc(func() []branchAction {
		query := strings.ToLower(strings.TrimSpace(s.actions.Query.Get()))
		var out []branchAction
		for _, a := range g.branchActions(e) {
			if a.separator || a.disabled || query != "" && !strings.Contains(strings.ToLower(a.label), query) {
				continue
			}
			out = append(out, a)
		}
		return out
	}, nil)
	items := func() []quickinput.Item {
		acts := shown.Get()
		items := make([]quickinput.Item, len(acts))
		for i, a := range acts {
			items[i] = quickinput.Item{Label: a.label}
		}
		return items
	}
	quickinput.View(e.name, s.actions, items, quickinput.Options{
		Placeholder: "Choose an action for " + e.name,
		OnClose:     func() { s.page.Set(nil) },
		OnAccept: func(i int, _ bool) {
			if acts := shown.Peek(); i >= 0 && i < len(acts) {
				s.open.Set(false)
				acts[i].run()
			}
		},
	})
}
