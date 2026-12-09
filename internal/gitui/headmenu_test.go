package gitui

import (
	"testing"

	"github.com/ZerGo0/editor/internal/git"
	"github.com/egoist/mygo/ui"
)

const openHEADFileItem = "Open File (HEAD)"

func TestOpenHEADFileIsDisabledWithoutAHEADVersion(t *testing.T) {
	t.Parallel()
	ui.TakeTurn(t)
	g, h, _ := repoWith(t, git.FileStatus{Path: "a.go", Index: '.', WorkTree: 'M'}, untrackedNew)
	tt := newTester(g, g.SideView)
	h.drain(t, func() bool { tt.Frame(); return tt.HasText("new.go") })
	for name, wantDisabled := range map[string]bool{"a.go": false, "new.go": true} {
		if err := tt.RightClick(name); err != nil {
			t.Fatal(err)
		}
		found := false
		for _, it := range tt.SystemMenu().Items {
			if it.Label == openHEADFileItem {
				found = true
				if it.Enabled == wantDisabled {
					t.Errorf("%s: %s disabled = %v, want %v", name, openHEADFileItem, !it.Enabled, wantDisabled)
				}
			}
		}
		if !found {
			t.Errorf("%s: no %s item", name, openHEADFileItem)
		}
		tt.CloseMenu()
	}
}
