package gitui

import (
	"fmt"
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
	open    bool
	query   string
	input   quickinput.State
	page    *branchEntry
	actions quickinput.State
	tags    []git.Tag
	tagsErr error
	loaded  bool
	gen     int
	spec    refSpec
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
		spec.title, spec.placeholder = checkoutDetachedTitle, "Select a branch to checkout in detached mode"
		spec.query.kinds = []branchKind{kindLocal, kindRemote}
		spec.actionsPage = false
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
	s.open, s.query, s.page = true, "", nil
	s.input, s.actions = quickinput.State{}, quickinput.State{}
	s.tags, s.tagsErr = nil, nil
	s.spec = spec
	if spec.withHead && g.snap.status != nil {
		s.spec.query.head = g.snap.status.OID
	}
	g.refreshNow()
	needTags := spec.items == nil && slices.Contains(spec.query.kinds, kindTag)
	s.loaded = !needTags
	if needTags {
		g.loadTags()
	}
}

func (g *Git) loadTags() {
	s := &g.branches
	s.gen++
	gen, r := s.gen, g.repo
	applog.Go(func() {
		tags, err := r.Tags(g.ctx)
		g.post(func() {
			if gen == s.gen {
				s.tags, s.tagsErr, s.loaded = tags, err, true
			}
		})
	})
}

func (g *Git) currentRefSkip() map[string]bool {
	skip := map[string]bool{}
	if st := g.snap.status; st != nil {
		if st.Branch != "" {
			skip[st.Branch] = true
		}
		if st.Upstream != "" {
			skip[st.Upstream] = true
		}
	}
	return skip
}

func (g *Git) pickRows(c *ui.Context) []pickRow {
	s := &g.branches
	text := strings.TrimSpace(s.query)
	if s.spec.items != nil {
		var rows []pickRow
		for _, i := range matchOrder(text, len(s.spec.items), func(i int) string { return s.spec.items[i].label }) {
			it := s.spec.items[i]
			rows = append(rows, pickRow{item: quickinput.Item{Label: it.label, Description: it.description, Icon: it.icon}, run: it.run})
		}
		return rows
	}
	var cmds []pickRow
	if s.spec.commands != nil {
		for _, cmd := range s.spec.commands(text) {
			cmds = append(cmds, pickRow{item: quickinput.Item{Label: cmd.label, Icon: cmd.icon}, run: cmd.run})
		}
	}
	q := s.spec.query
	q.text = s.query
	var picks []pickRow
	group := ""
	for _, e := range buildBranchEntries(g.snap.branches, s.tags, q) {
		if e.header {
			group = e.title
			continue
		}
		picks = append(picks, g.entryRow(e, group, c.Now()))
	}
	if len(picks) == 0 && s.spec.emptyRow != "" && s.loaded && text == "" {
		picks = append(picks, pickRow{item: quickinput.Item{Label: s.spec.emptyRow, Icon: icons.Info}})
	}
	if text == "" || s.spec.pinCommands {
		return append(cmds, picks...)
	}
	if len(picks) > 0 && len(cmds) > 0 {
		cmds[0].item.Group = separatorGroup
	}
	return append(picks, cmds...)
}

func (g *Git) entryRow(e branchEntry, group string, now time.Time) pickRow {
	s := &g.branches
	pick := s.spec.pick
	it := quickinput.Item{Label: e.name, Group: group, Icon: refIcon(e.kind), Description: refDescription(e, now)}
	row := pickRow{item: it, run: func() { pick(e) }}
	if s.spec.actionsPage && e.kind != kindHead {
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

func (g *Git) branchesPopup(c *ui.Context) {
	s := &g.branches
	if !s.open {
		return
	}
	if !g.ready() {
		s.open = false
		return
	}
	if s.page != nil {
		g.branchPage(c, *s.page)
		return
	}
	rows := g.pickRows(c)
	items := make([]quickinput.Item, len(rows))
	for i, row := range rows {
		items[i] = row.item
	}
	empty := noMatches
	if s.tagsErr != nil {
		empty = "Cannot load tags: " + s.tagsErr.Error()
	}
	res := quickinput.View(c, s.spec.title, &s.input, items, quickinput.Options{Placeholder: s.spec.placeholder, Busy: g.busy != "", Empty: empty})
	s.query = s.input.Query
	switch {
	case res.Closed:
		s.open = false
	case res.Pressed >= 0 && res.Pressed < len(rows):
		s.page, s.actions = rows[res.Pressed].more, quickinput.State{}
	case res.Accepted >= 0 && res.Accepted < len(rows):
		s.open = false
		if run := rows[res.Accepted].run; run != nil {
			run()
		}
	}
}

func (g *Git) branchPage(c *ui.Context, e branchEntry) {
	s := &g.branches
	var acts []branchAction
	for _, a := range g.branchActions(e) {
		if !a.separator && !a.disabled {
			acts = append(acts, a)
		}
	}
	query := strings.ToLower(strings.TrimSpace(s.actions.Query))
	var shown []branchAction
	items := make([]quickinput.Item, 0, len(acts))
	for _, a := range acts {
		if query != "" && !strings.Contains(strings.ToLower(a.label), query) {
			continue
		}
		shown = append(shown, a)
		items = append(items, quickinput.Item{Label: a.label})
	}
	res := quickinput.View(c, e.name, &s.actions, items, quickinput.Options{Placeholder: "Choose an action for " + e.name})
	switch {
	case res.Closed:
		s.page = nil
	case res.Accepted >= 0:
		s.open = false
		shown[res.Accepted].run()
	}
}
