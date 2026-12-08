package ghshared

import (
	"github.com/ZerGo0/editor/internal/design"
	"github.com/ZerGo0/editor/internal/design/action"
	"github.com/ZerGo0/editor/internal/design/feedback"
	"github.com/ZerGo0/editor/internal/design/list"
	"github.com/ZerGo0/editor/internal/design/token"
	s "github.com/egoist/mygo/style"
	"github.com/egoist/mygo/ui"
)

const RetryLabel = "Retry"

func MutedText[V string | func() string](text V) ui.Element {
	return design.Text(text, token.TextCaption)
}

func MetaText(text string) ui.Element {
	return token.TextCaption.WholeText(text).Style(s.TextColor(token.Of().Text.Secondary), s.SingleLine(true))
}

func ErrorNotice(err error, retry func()) {
	feedback.Notice(feedback.NoticeOptions{Tone: token.ToneError, Text: ErrorText(err), Action: RetryLabel, OnAction: retry})
}

func SmallButton(label string, disabled func() bool) ui.Element {
	return action.Button(label, action.ButtonOptions{Small: true, Disabled: disabled})
}

func GhostButton(label, id string) ui.Element {
	return action.Button(label, action.ButtonOptions{Variant: action.Ghost, Small: true, ID: id})
}

func Options(values []string) []action.Option[string] {
	out := make([]action.Option[string], len(values))
	for i, v := range values {
		out[i] = action.Option[string]{Value: v, Label: v}
	}
	return out
}

func ErrorItem(err error, retry func()) list.Item {
	return list.Item{Depth: 1, Tone: token.ToneError, Label: ErrorText(err), Tooltip: ErrorText(err), Trailing: func() {
		GhostButton(RetryLabel, "retry").OnClick(retry)
	}}
}

func ToggleSectionWithArrows(open *ui.Signal[bool], k ui.KeyEvent) bool {
	if k.Mods != 0 {
		return false
	}
	switch {
	case !open.Peek() && k.Key == ui.KeyRight:
		open.Set(true)
	case open.Peek() && k.Key == ui.KeyLeft:
		open.Set(false)
	default:
		return false
	}
	return true
}

func CreateFooter(busy, blocked func() string) ui.Element {
	ui.DynamicOn(busy, func(status string) {
		if status != "" {
			feedback.Spinner(status)
			MutedText(status + "...")
		}
	})
	ui.Show(func() bool { return blocked() != "" }, func() { MutedText(blocked) })
	return action.Button("Create", action.ButtonOptions{Variant: action.Primary, Disabled: func() bool { return blocked() != "" || busy() != "" }})
}
