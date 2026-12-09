package detail

import (
	"testing"

	"github.com/ZerGo0/editor/internal/design/action"
	"github.com/ZerGo0/editor/internal/design/token"
	"github.com/egoist/mygo/ui"
)

const (
	testWidth  = 800
	testHeight = 600
)

func TestPageLayout(t *testing.T) {
	merged := false
	busy := ui.NewSignal(false)
	tt := ui.NewTester(func() {
		Page(func() {
			Header(HeaderOptions{Title: "Fix layout", Number: 12, Busy: busy.Get, Toolbar: func() {
				action.Button("Merge", action.ButtonOptions{}).OnClick(func() { merged = true })
			}})
			Body("Pull request", token.PageMaxWidth, func() {
				Card("Checks", CardOptions{Count: 2}, func() { ui.Text("2 of 2 checks passed") })
				Property("Labels", func() { ui.Text("bug") }, nil)
				Comment(CommentOptions{Author: "octo", Verb: "commented", Time: "1h ago"}, func() { ui.Text("Looks good") })
				Activity("octo", "closed this pull request", "2h ago")
			})
		})
	}, testWidth, testHeight)
	if u := tt.Untracked(); len(u) != 0 {
		t.Errorf("untracked reads: %v", u)
	}
	for _, name := range []string{"Checks", "Labels", "octo commented"} {
		if _, ok := tt.AccessNamed(name); !ok {
			t.Errorf("no element named %q", name)
		}
	}
	if err := tt.Click("Merge"); err != nil || !merged {
		t.Fatalf("Merge click: %v, merged %v", err, merged)
	}
	if _, ok := tt.AccessByRole(ui.RoleProgress, "Fix layout"); ok {
		t.Fatal("progress bar shown while not busy")
	}
	busy.Set(true)
	tt.Frame()
	if _, ok := tt.AccessByRole(ui.RoleProgress, "Fix layout"); !ok {
		t.Fatal("no progress bar while busy")
	}
}
