package gitui

import (
	"fmt"
	"strings"

	"github.com/ZerGo0/editor/internal/design/quickinput"
	"github.com/ZerGo0/editor/internal/icons"
	"github.com/egoist/mygo/ui"
)

type pickChoice struct {
	label       string
	description string
	icon        *ui.SVG
	run         func()
}

type quickPickState struct {
	open        bool
	placeholder string
	choices     []pickChoice
	input       quickinput.State
}

func (g *Git) openQuickPick(placeholder string, choices []pickChoice) {
	g.picker = quickPickState{open: true, placeholder: placeholder, choices: choices}
}

func (g *Git) quickPickPopup(c *ui.Context) {
	s := &g.picker
	if !s.open {
		return
	}
	if !g.ready() {
		s.open = false
		return
	}
	order := matchOrder(strings.TrimSpace(s.input.Query), len(s.choices), func(i int) string { return s.choices[i].label })
	items := make([]quickinput.Item, len(order))
	for i, idx := range order {
		ch := s.choices[idx]
		items[i] = quickinput.Item{Label: ch.label, Description: ch.description, Icon: ch.icon}
	}
	res := quickinput.View(c, s.placeholder, &s.input, items, quickinput.Options{Placeholder: s.placeholder})
	switch {
	case res.Closed:
		s.open = false
	case res.Accepted >= 0 && res.Accepted < len(order):
		ch := s.choices[order[res.Accepted]]
		s.open = false
		ch.run()
	}
}

func (g *Git) addRemoteChoice() pickChoice {
	return pickChoice{label: addNewRemoteLabel, icon: icons.Plus, run: func() { g.Run(addRemoteCommand) }}
}

func (g *Git) pickFetchRemote() {
	remotes := g.snap.remotes
	upstream := g.upstreamTarget().remote
	choices := make([]pickChoice, 0, len(remotes)+1)
	for _, r := range remotes {
		choice := pickChoice{label: r.Name, description: r.FetchURL, run: func() { g.runFetch(fetchSpec{remote: r.Name}) }}
		if r.Name == upstream {
			choices = append([]pickChoice{choice}, choices...)
		} else {
			choices = append(choices, choice)
		}
	}
	choices = append(choices, pickChoice{label: "Fetch all remotes", icon: icons.Fetch, run: func() { g.runFetch(fetchSpec{all: true}) }})
	g.openQuickPick("Select a remote to fetch", choices)
}

func (g *Git) pickPushRemote(branch string, run func(remote string)) {
	g.pickRemoteToPublish(branch, true, run)
}

func (g *Git) pickPublishRemote(branch string, run func(remote string)) {
	g.pickRemoteToPublish(branch, false, run)
}

func (g *Git) pickRemoteToPublish(branch string, requirePushURL bool, run func(remote string)) {
	choices := make([]pickChoice, 0, len(g.snap.remotes)+1)
	for _, r := range g.snap.remotes {
		if requirePushURL && r.PushURL == "" {
			continue
		}
		choices = append(choices, pickChoice{label: r.Name, description: r.PushURL, run: func() { run(r.Name) }})
	}
	choices = append(choices, g.addRemoteChoice())
	g.openQuickPick(fmt.Sprintf("Pick a remote to publish the branch \"%s\" to:", branch), choices)
}
