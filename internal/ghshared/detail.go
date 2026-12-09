package ghshared

import (
	"strconv"
	"strings"

	"github.com/ZerGo0/editor/internal/design/action"
	"github.com/ZerGo0/editor/internal/design/detail"
	"github.com/ZerGo0/editor/internal/design/feedback"
	"github.com/ZerGo0/editor/internal/design/field"
	s "github.com/egoist/mygo/style"
	"github.com/egoist/mygo/ui"
)

const commentLines = 6

type DetailPhase int

const (
	DetailPhaseFailed DetailPhase = iota
	DetailPhaseLoading
	DetailPhaseShown
)

type DetailKey struct {
	Phase DetailPhase
	Err   error
}

func DetailPage(number int, key func() DetailKey, retry, shown func()) {
	detail.Page(func() {
		ui.DynamicOn(key, func(k DetailKey) {
			switch k.Phase {
			case DetailPhaseFailed:
				DetailLoadFailed(number, k.Err, retry)
			case DetailPhaseLoading:
				DetailLoading(number)
			default:
				shown()
			}
		})
	})
}

func DetailLoading(number int) {
	detail.Loading("Loading #" + strconv.Itoa(number) + "...")
}

func DetailLoadFailed(number int, err error, retry func()) {
	detail.Centered(func() {
		feedback.Error("Cannot load #"+strconv.Itoa(number), err, retry)
	})
}

func CommentBox(draft *ui.Signal[string], busy func() string, post func()) {
	detail.Card("Add a comment", detail.CardOptions{}, func() {
		field.TextArea("Comment", draft, field.AreaOptions{Placeholder: "Leave a comment (Markdown is supported)", MinLines: commentLines, ID: "comment"})
		ui.Row().Style(s.Justify(s.End), s.Width(s.Fill)).Children(func() {
			disabled := func() bool { return strings.TrimSpace(draft.Get()) == "" || busy() != "" }
			action.Button("Add Comment", action.ButtonOptions{Variant: action.Primary, Disabled: disabled}).OnClick(post)
		})
	})
}
