package issueui

import (
	"testing"
	"time"

	"github.com/ZerGo0/editor/internal/design/pane"
	"github.com/ZerGo0/editor/internal/ghshared/ghtest"
	"github.com/egoist/mygo/ui"
)

const (
	stateStackHeight = 420
	stateScrollDelta = 1000
)

func TestIssuesStateStaysInsideItsPane(t *testing.T) {
	hs := newHarness(t)
	hs.local.remotes = nil
	hs.start(t)
	stack := pane.NewStackState()
	tt := ui.NewTester(func() {
		pane.Stack(&stack, []pane.Pane{
			{ID: "issues", Title: "Issues", Body: hs.i.SideView},
			{ID: "notifications", Title: "Notifications", Body: func() { ui.Text("No notifications") }},
		})
	}, ghtest.SideWidth, stateStackHeight)
	tt.Frame()
	next, ok := tt.AccessByRole(ui.RoleDisclosure, "Notifications")
	if !ok {
		t.Fatalf("no notifications header: %q", tt.Texts())
	}
	tt.Wheel(ui.Point{X: ghtest.SideWidth / 2, Y: next.Bounds.Y / 2}, 0, stateScrollDelta, true, 0)
	tt.Advance(time.Second)
	for _, label := range []string{"Check Again", "Copy Command"} {
		button, ok := tt.AccessByRole(ui.RoleButton, label)
		if !ok {
			t.Fatalf("no %q button: %q", label, tt.Texts())
		}
		if bottom := button.Bounds.Y + button.Bounds.H; bottom > next.Bounds.Y {
			t.Errorf("%q ends at %.0f, below the Notifications header at %.0f", label, bottom, next.Bounds.Y)
		}
	}
}
