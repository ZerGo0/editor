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
