package prui

import (
	"github.com/ZerGo0/editor/internal/design/badge"
	"github.com/ZerGo0/editor/internal/design/token"
	"github.com/ZerGo0/editor/internal/github"
	"github.com/ZerGo0/editor/internal/icons"
	s "github.com/egoist/mygo/style"
	"github.com/egoist/mygo/ui"
)

var checkIconShape = s.Of(s.Width(token.IconSizeSmall.Px()), s.Height(token.IconSizeSmall.Px()), s.NoShrink(true))

func stateTone(pr github.PullRequest) token.Tone {
	switch prStateLabel(pr) {
	case prStateMerged:
		return token.ToneInfo
	case prStateClosed:
		return token.ToneError
	case prStateDraft:
		return token.ToneNeutral
	}
	return token.ToneSuccess
}

func mutedTag(text string) ui.Element {
	return badge.Tag(text, badge.TagOptions{})
}

func branchChip(name string) ui.Element {
	return badge.Tag(name, badge.TagOptions{Icon: icons.GitBranch, Tooltip: "Branch"})
}

func checkAppearance(state checkState) (*ui.SVG, token.Tone, bool) {
	switch state {
	case checkSuccess:
		return icons.Check, token.ToneSuccess, true
	case checkFailure:
		return icons.Error, token.ToneError, true
	case checkPending:
		return icons.Dot, token.ToneWarning, true
	}
	return nil, token.ToneNeutral, false
}

func checkIcon(state checkState) {
	svg, tone, ok := checkAppearance(state)
	if !ok {
		return
	}
	ui.Icon(svg).Style(checkIconShape, s.TextColor(token.Of().Tone(tone))).Label(checkStateLabel(state))
}
