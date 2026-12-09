package feedback

import (
	"testing"

	"github.com/ZerGo0/editor/internal/design/token"
	"github.com/egoist/mygo/ui"
)

const (
	noticeMessage    = "Cannot reach GitHub. Check your connection."
	noticeAction     = "Retry"
	narrowSidebar    = 170
	wideNotice       = 600
	noticeTestHeight = 300
)

func noticeLayout(t *testing.T, width float32) (text, button ui.AccessInfo) {
	t.Helper()
	tt := ui.NewTester(func() {
		Notice(NoticeOptions{Tone: token.ToneError, Text: noticeMessage, Action: noticeAction, OnAction: func() {}})
	}, width, noticeTestHeight)
	tt.Frame()
	text, ok := tt.AccessByRole(ui.RoleText, noticeMessage)
	if !ok {
		t.Fatal("no notice text")
	}
	button, ok = tt.AccessByRole(ui.RoleButton, noticeAction)
	if !ok {
		t.Fatal("no notice action")
	}
	return text, button
}

func TestNoticeMovesTheActionBelowTextThatDoesNotFit(t *testing.T) {
	text, button := noticeLayout(t, narrowSidebar)
	if button.Bounds.Y < text.Bounds.Y+text.Bounds.H {
		t.Fatalf("narrow: action %+v sits next to the text %+v and squeezes it", button.Bounds, text.Bounds)
	}
	text, button = noticeLayout(t, wideNotice)
	if button.Bounds.Y >= text.Bounds.Y+text.Bounds.H {
		t.Fatalf("wide: action %+v moved below the text %+v that fits next to it", button.Bounds, text.Bounds)
	}
}
