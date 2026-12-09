package filediff

import (
	"testing"

	"github.com/ZerGo0/editor/internal/design/action"
	"github.com/ZerGo0/editor/internal/design/token"
	"github.com/ZerGo0/editor/internal/icons"
	"github.com/egoist/mygo/ui"
)

const (
	testPath    = "internal/ui/widget.go"
	testWidth   = 900
	testHeight  = 120
	testAdds    = 12
	testDels    = 3
	testOldPath = "internal/ui/old.go"
)

func TestHeaderTogglesAndMarksViewed(t *testing.T) {
	open, viewed := ui.NewSignal(true), ui.NewSignal(false)
	tt := ui.NewTester(func() {
		Header(HeaderOptions{
			Path: testPath, Status: token.GitModified, Adds: testAdds, Dels: testDels, Open: open.Get, Viewed: viewed.Get,
			OnToggle: func() { open.Set(!open.Peek()) },
			OnViewed: viewed.Set,
		})
	}, testWidth, testHeight)
	for _, want := range []string{"widget.go", "internal/ui/", "+12", "-3"} {
		if !tt.HasText(want) {
			t.Errorf("no %q in %v", want, tt.Texts())
		}
	}
	if err := tt.Click("Collapse " + testPath); err != nil || open.Peek() {
		t.Fatalf("collapse: %v, open %v", err, open.Peek())
	}
	if _, ok := tt.AccessByRole(ui.RoleDisclosure, "Expand "+testPath); !ok {
		t.Errorf("toggle not renamed after collapse: %v", tt.Texts())
	}
	if err := tt.Click("Viewed"); err != nil || !viewed.Peek() {
		t.Fatalf("viewed: %v, viewed %v", err, viewed.Peek())
	}
	viewed.Set(false)
	if n, ok := tt.AccessByRole(ui.RoleCheckBox, "Viewed"); !ok || n.Checked {
		t.Errorf("checkbox does not follow Viewed: %+v", n)
	}
	if u := tt.Untracked(); len(u) != 0 {
		t.Errorf("untracked reads: %v", u)
	}
}

func TestHeaderShowsRenamesAndHidesUnknownCounts(t *testing.T) {
	tt := ui.NewTester(func() {
		Header(HeaderOptions{Path: testPath, OldPath: testOldPath, Status: token.GitRenamed, Adds: CountHidden, Dels: CountHidden})
	}, testWidth, testHeight)
	if !tt.HasText(testOldPath + " \u2192 ") {
		t.Errorf("no rename in %v", tt.Texts())
	}
	if tt.HasText("+0") {
		t.Errorf("counts shown: %v", tt.Texts())
	}
	if _, ok := tt.AccessByRole(ui.RoleCheckBox, "Viewed"); ok {
		t.Error("Viewed offered without a handler")
	}
}

func TestHeaderActionsAreInAToolbar(t *testing.T) {
	ran := false
	tt := ui.NewTester(func() {
		Header(HeaderOptions{Path: testPath, Open: func() bool { return true }, Adds: 1, Dels: 1, Actions: func() {
			action.IconButton(icons.Plus, "Stage Changes", action.IconOptions{}).OnClick(func() { ran = true })
		}})
	}, testWidth, testHeight)
	if _, ok := tt.AccessByRole(ui.RoleToolbar, testPath+" Actions"); !ok {
		t.Fatalf("no toolbar: %v", tt.Texts())
	}
	if err := tt.Click("Stage Changes"); err != nil || !ran {
		t.Fatalf("action: %v, ran %v", err, ran)
	}
}
