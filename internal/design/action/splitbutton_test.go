package action

import (
	"testing"

	"github.com/egoist/mygo/ui"
)

func newSplitTester(o SplitOptions, width, height float32) *ui.Tester {
	o.Menu = func(m *ui.Menu) { Item(m, "Commit and Push", ItemOptions{}) }
	return ui.NewTester(func() { SplitButton("Commit", o) }, width, height)
}

func TestWideSplitButtonFillsWidth(t *testing.T) {
	const width, height = 400, 100
	tt := newSplitTester(SplitOptions{Variant: Primary, Wide: true}, width, height)
	info, ok := tt.AccessByRole(ui.RoleGroup, "Commit")
	if !ok {
		t.Fatal("no split button group")
	}
	if info.Bounds.W < width/2 {
		t.Fatalf("wide split button is %.0f wide in %d", info.Bounds.W, width)
	}
}
