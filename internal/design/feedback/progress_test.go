package feedback

import (
	"testing"

	"github.com/egoist/mygo/ui"
)

func TestTaskShowsLabelAndCancels(t *testing.T) {
	cancelled := false
	tt := ui.NewTester(func() {
		Task("Fetch: Receiving objects 45%", TaskOptions{Value: func() float64 { return 0.4 }, Cancel: "Cancel Fetch", OnCancel: func() { cancelled = true }})
	}, 300, 100)
	if !tt.HasText("Fetch: Receiving objects 45%") {
		t.Fatalf("texts %q", tt.Texts())
	}
	if err := tt.Click("Cancel Fetch"); err != nil || !cancelled {
		t.Fatalf("Cancel Fetch: %v %v", err, cancelled)
	}
}

func TestTaskWithoutCancelHasNoButton(t *testing.T) {
	tt := ui.NewTester(func() { Task("Commit...", TaskOptions{}) }, 300, 100)
	if _, ok := tt.AccessNamed("Cancel"); ok {
		t.Fatal("a cancel button shows without a handler")
	}
}

func TestTaskFollowsItsLabelAndValue(t *testing.T) {
	label, value := ui.NewSignal("Fetch: 10%"), ui.NewSignal(0.1)
	tt := ui.NewTester(func() { Task(label, TaskOptions{Value: value.Get}) }, 300, 100)
	label.Set("Fetch: 60%")
	value.Set(0.6)
	tt.Frame()
	if !tt.HasText("Fetch: 60%") {
		t.Fatalf("texts %q", tt.Texts())
	}
	bar, ok := tt.AccessByRole(ui.RoleProgress, "Fetch: 60%")
	if !ok || bar.Now != 0.6 {
		t.Fatalf("progress %+v %v", bar, ok)
	}
}
