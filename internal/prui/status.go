package prui

import (
	"fmt"

	"github.com/ZerGo0/editor/internal/design/chrome"
	"github.com/ZerGo0/editor/internal/design/token"
	"github.com/ZerGo0/editor/internal/github"
	"github.com/ZerGo0/editor/internal/icons"
	"github.com/egoist/mygo/ui"
)

type statusKey struct {
	number int
	title  string
	state  checkState
}

func (p *PRs) statusKey() statusKey {
	if p.Closed() || !p.ready() {
		return statusKey{}
	}
	pr := p.current.Get().pr
	if pr == nil {
		return statusKey{}
	}
	return statusKey{number: pr.Number, title: pr.Title, state: p.checkOf(pr.Number)}
}

func (p *PRs) StatusItems() {
	ui.DynamicOn(p.statusKey, func(k statusKey) {
		if k.number == 0 {
			return
		}
		label := fmt.Sprintf("Pull request #%d", k.number)
		tip := fmt.Sprintf("#%d %s", k.number, k.title)
		if text := checkStateLabel(k.state); text != "" {
			label += ", " + text
			tip += "\n" + text
		}
		_, tone, _ := checkAppearance(k.state)
		chrome.StatusItem(fmt.Sprintf("#%d", k.number), chrome.StatusOptions{Icon: icons.PullRequest, Label: label, Tooltip: tip, Tone: statusTone(tone),
			OnClick: func() { p.openPR(k.number, p.currentPR(k.number)) }})
	})
}

func (p *PRs) currentPR(number int) *github.PullRequest {
	if pr := p.current.Peek().pr; pr != nil && pr.Number == number {
		return pr
	}
	return nil
}

func statusTone(t token.Tone) token.Tone {
	if t == token.ToneSuccess {
		return token.ToneNeutral
	}
	return t
}
