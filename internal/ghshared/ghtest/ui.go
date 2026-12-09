package ghtest

import (
	"context"
	"testing"

	"github.com/egoist/mygo/style"
	"github.com/egoist/mygo/ui"
)

const (
	SideWidth    = 360
	SideHeight   = 640
	DetailWidth  = 1000
	DetailHeight = 1400
	StatusHeight = 40
)

func MustHaveText(t *testing.T, tt *ui.Tester, texts ...string) {
	t.Helper()
	for _, s := range texts {
		if !tt.HasText(s) {
			t.Errorf("missing text %q in %q", s, tt.Texts())
		}
	}
}

func MustBeDisabled(t *testing.T, tt *ui.Tester, label string) {
	t.Helper()
	if a, ok := tt.AccessByRole(ui.RoleButton, label); !ok || !a.Disabled {
		t.Fatalf("%s must start disabled: %+v %v", label, a, ok)
	}
}

func SubmitComment(t *testing.T, tt *ui.Tester, draft *ui.Signal[string], text string) {
	t.Helper()
	draft.Set(text)
	tt.Frame()
	MustClick(t, tt, "Add Comment")
}

func FailComment(t *testing.T, h *FakeHost, tt *ui.Tester, draft *ui.Signal[string], busy *ui.Signal[string], text string) {
	t.Helper()
	SubmitComment(t, tt, draft, text)
	h.PumpFailure(t, busy)
	if draft.Peek() != text {
		t.Errorf("a failed comment must keep the draft, got %q", draft.Peek())
	}
}

func MustClick(t *testing.T, tt *ui.Tester, label string) {
	t.Helper()
	if err := tt.Click(label); err != nil {
		t.Fatalf("click %q: %v (texts %q)", label, err, tt.Texts())
	}
}

func SideTester(actions, view, overlay func()) *ui.Tester {
	return ui.NewTester(func() {
		ui.Column().Style(style.Width(style.Fill), style.Height(style.Fill)).Children(func() {
			ui.Row().Children(func() { actions() })
			view()
		})
		if overlay != nil {
			overlay()
		}
	}, SideWidth, SideHeight)
}

func StatusTester(items func()) *ui.Tester {
	return ui.NewTester(func() { ui.Row().Children(func() { items() }) }, SideWidth, StatusHeight)
}

func (h *FakeHost) ViewTester(id string, overlay func()) *ui.Tester {
	return ui.NewTester(func() {
		ui.Column().Style(style.Width(style.Fill), style.Height(style.Fill)).Children(func() { h.Views[id]() })
		if overlay != nil {
			overlay()
		}
	}, DetailWidth, DetailHeight)
}

func OpenLocal[L any](failure *error, local func() L) func(context.Context, string) (L, error) {
	return func(context.Context, string) (L, error) {
		if *failure != nil {
			var none L
			return none, *failure
		}
		return local(), nil
	}
}
