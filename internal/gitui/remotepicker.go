package gitui

import (
	"fmt"
	"slices"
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
	open        *ui.Signal[bool]
	session     *ui.Signal[int]
	placeholder string
	choices     []pickChoice
	input       *quickinput.State
}

func newQuickPickState() quickPickState {
	return quickPickState{open: ui.NewSignal(false), session: ui.NewSignal(0), input: quickinput.NewState()}
}

func (g *Git) openQuickPick(placeholder string, choices []pickChoice) {
	s := &g.picker
	s.placeholder, s.choices = placeholder, choices
	s.input.Reset("")
	s.session.Set(s.session.Peek() + 1)
	s.open.Set(true)
}

func (g *Git) quickPickPopup() {
	s := &g.picker
	g.closeWhenUnavailable(s.open)
	ui.Show(s.open, func() {
		ui.DynamicOn(s.session.Get, func(int) { g.quickPicker() })
	})
}

func (g *Git) quickPicker() {
	s := &g.picker
	choices := s.choices
	order := ui.NewMemoFunc(func() []int {
		return matchOrder(strings.TrimSpace(s.input.Query.Get()), len(choices), func(i int) string { return choices[i].label })
	}, slices.Equal[[]int])
	items := func() []quickinput.Item {
		idx := order.Get()
		items := make([]quickinput.Item, len(idx))
		for i, at := range idx {
			ch := choices[at]
			items[i] = quickinput.Item{Label: ch.label, Description: ch.description, Icon: ch.icon}
		}
		return items
	}
	quickinput.View(s.placeholder, s.input, items, quickinput.Options{
		Placeholder: s.placeholder,
		OnClose:     func() { s.open.Set(false) },
		OnAccept: func(i int, _ bool) {
			if idx := order.Peek(); i >= 0 && i < len(idx) {
				s.open.Set(false)
				choices[idx[i]].run()
			}
		},
	})
}

func (g *Git) addRemoteChoice() pickChoice {
	return pickChoice{label: addNewRemoteLabel, icon: icons.Plus, run: func() { g.Run(addRemoteCommand) }}
}

func (g *Git) pickFetchRemote() {
	remotes := g.remoteList()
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
	choices := make([]pickChoice, 0, len(g.remoteList())+1)
	for _, r := range g.remoteList() {
		if requirePushURL && r.PushURL == "" {
			continue
		}
		choices = append(choices, pickChoice{label: r.Name, description: r.PushURL, run: func() { run(r.Name) }})
	}
	choices = append(choices, g.addRemoteChoice())
	g.openQuickPick(fmt.Sprintf("Pick a remote to publish the branch \"%s\" to:", branch), choices)
}
