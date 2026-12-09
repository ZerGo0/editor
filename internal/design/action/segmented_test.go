package action

import (
	"testing"

	"github.com/egoist/mygo/ui"
)

func TestSegmentedChoosesWithClick(t *testing.T) {
	layout := ui.NewSignal(0)
	tt := ui.NewTester(func() {
		Segmented("Diff layout", layout, []string{"Split", "Unified"}, SegmentedOptions{})
		MenuButton("More", ButtonOptions{}, func(m *ui.Menu) { Item(m, "Copy Link", ItemOptions{}) })
	}, 400, 120)
	if err := tt.Click("Unified"); err != nil || layout.Peek() != 1 {
		t.Fatalf("Unified click: %v, layout %d", err, layout.Peek())
	}
	if err := tt.Click("More"); err != nil {
		t.Fatal(err)
	}
	if _, ok := tt.AccessByRole(ui.RoleMenuItem, "Copy Link"); !ok {
		t.Fatal("the menu did not open")
	}
}
