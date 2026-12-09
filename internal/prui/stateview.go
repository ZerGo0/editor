package prui

import (
	"github.com/ZerGo0/editor/internal/ghshared"
	"github.com/ZerGo0/editor/internal/github"
	"github.com/egoist/mygo/style"
	"github.com/egoist/mygo/ui"
)

var stateWording = ghshared.StateWording{
	NoRepoDetail: "Open a folder that is a Git repository to see its pull requests.",
	ErrorTitle:   "Cannot load pull requests",
}

func (p *PRs) ready() bool {
	return p.Phase() == ghshared.PhaseReady
}

func (p *PRs) Ready() bool {
	return !p.Closed() && p.ready()
}

func (p *PRs) StateView(retry func()) {
	ui.DynamicOn(func() bool { return !p.Closed() && !p.ready() }, func(show bool) {
		if show {
			ghshared.StateView(func() ghshared.StateMessage { return p.StateMessage(p.repo.Host) }, retry).Style(style.Grow(1))
		}
	})
}

func (p *PRs) stateView() {
	p.ConnectionPane(func() github.Remote { return p.repo })
}
