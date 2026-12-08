package action

import (
	"testing"

	"github.com/egoist/mygo/ui"
)

func TestChipIsASelectedTab(t *testing.T) {
	active := ui.NewSignal("Files")
	tt := ui.NewTester(func() {
		ui.Row().Role(ui.RoleTabList).Children(func() {
			for _, name := range []string{"All", "Files"} {
				Chip(name, ChipOptions{Active: func() bool { return active.Get() == name }, Count: "2", Keys: "⌘2"}).OnClick(func() {
					active.Set(name)
				})
			}
		})
	}, 300, 80)
	if files, ok := tt.AccessByRole(ui.RoleTab, "Files"); !ok || !files.Selected {
		t.Fatalf("Files chip = %+v", files)
	}
	if err := tt.Click("All"); err != nil || active.Peek() != "All" {
		t.Fatalf("click All: %v active %q", err, active.Peek())
	}
	if all, _ := tt.AccessByRole(ui.RoleTab, "All"); !all.Selected {
		t.Fatalf("All chip = %+v, want it selected after the click", all)
	}
}
