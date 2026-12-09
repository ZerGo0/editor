package workspace

import (
	"path/filepath"
	"testing"

	"github.com/ZerGo0/editor/internal/layout"
	"github.com/ZerGo0/editor/internal/session"
	"github.com/ZerGo0/editor/internal/testutil"
	"github.com/egoist/mygo/ui"
	"github.com/egoist/mygo/ui/editor"
)

func TestMountingARestoredTabWritesNoSignalInABody(t *testing.T) {
	t.Parallel()
	ui.TakeTurn(t)
	w, root := stateWorkspace(t, session.Project{})
	tab, _ := openTab(t, w, filepath.Join(root, "a.go"))
	tab.Editor.GoTo(editor.Pos{Line: stateLine})
	back := newTestWorkspace(t, root, w.env, w.Snapshot())
	tt := ui.NewTester(back.View, testWideW, testViewH)
	tt.Frame()
	tt.Frame()
	testutil.MustBeQuiet(t, tt)
}

func TestSplittingDownWritesNoSignalInABody(t *testing.T) {
	t.Parallel()
	ui.TakeTurn(t)
	w, root := stateWorkspace(t, session.Project{})
	tab, _ := openTab(t, w, filepath.Join(root, "a.go"))
	tab.Editor.GoTo(editor.Pos{Line: stateLine})
	tt := ui.NewTester(w.View, testWideW, testViewH)
	tt.Frame()
	tt.Frame()
	w.SplitEditor(layout.Down)
	tt.Frame()
	tt.Frame()
	if len(w.layout.Groups()) != 2 {
		t.Fatal("no second group")
	}
	testutil.MustBeQuiet(t, tt)
}

func TestTogglingThePanelReadsNoSignalOutsideABinding(t *testing.T) {
	t.Parallel()
	ui.TakeTurn(t)
	w, tt := resizeBed(t)
	w.TogglePanel()
	tt.Frame()
	tt.Frame()
	if a, ok := tt.AccessByRole(ui.RoleTab, "Problems"); !ok || !a.Selected {
		t.Fatalf("the Problems tab is not selected: %+v", a)
	}
	w.TogglePanel()
	tt.Frame()
	w.TogglePanel()
	tt.Frame()
	testutil.MustBeQuiet(t, tt)
}
