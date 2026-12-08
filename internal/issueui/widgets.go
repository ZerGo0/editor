package issueui

import (
	"github.com/ZerGo0/editor/internal/design/action"
	"github.com/ZerGo0/editor/internal/design/badge"
	"github.com/ZerGo0/editor/internal/design/token"
	"github.com/ZerGo0/editor/internal/github"
	"github.com/egoist/mygo/ui"
)

func stateTone(issue github.Issue) token.Tone {
	if isOpen(issue) {
		return token.ToneSuccess
	}
	return token.ToneInfo
}

func stateTag(issue github.Issue) ui.Element {
	return badge.Tag(stateLabel(issue), badge.TagOptions{Tone: stateTone(issue)})
}

func mutedTag(text string) ui.Element {
	return badge.Tag(text, badge.TagOptions{})
}

func labelTag(label github.Label) ui.Element {
	return badge.Tag(label.Name, badge.TagOptions{Hex: label.Color})
}

func primaryButton(label string, disabled func() bool) ui.Element {
	return action.Button(label, action.ButtonOptions{Variant: action.Primary, Small: true, Disabled: disabled})
}
