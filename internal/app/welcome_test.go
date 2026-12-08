package app

import (
	"path/filepath"
	"testing"

	"github.com/ZerGo0/editor/internal/session"
	"github.com/egoist/mygo/ui"
)

func TestWelcomeShowsStaleProjectsAndTakesTheKeyboard(t *testing.T) {
	a := newMenuApp(t)
	a.store, _ = session.Load(filepath.Join(t.TempDir(), sessionFile))
	first, gone := t.TempDir(), filepath.Join(t.TempDir(), "gone-project")
	a.store.State.Recent = []string{first, gone}
	a.checkRecent()
	a.home.notice.Set(&unopened{message: "The folder gone-project no longer exists", recent: gone})
	tt := ui.NewTester(a.welcomeView, welcomeWidth, welcomeHeight)
	tt.Frame()
	tt.Frame()
	texts := tt.Texts()
	for _, want := range []string{missingFolder, "The folder gone-project no longer exists", removeRecent, "Open Folder...", "Open File...", newFileTitle + "..."} {
		if !tt.HasText(want) {
			t.Errorf("Welcome lacks %q: %v", want, texts)
		}
	}
	if got := a.home.chosen.Peek(); got != first {
		t.Fatalf("Recent Projects chose %q at first, want %q", got, first)
	}
	if err := tt.Focus(recentTitle); err != nil {
		t.Fatal(err)
	}
	tt.Key(0, ui.KeyDown)
	tt.Frame()
	if got := a.home.chosen.Peek(); got != gone {
		t.Fatalf("Down in Recent Projects chose %q, want %q", got, gone)
	}
	if reads := tt.Untracked(); len(reads) != 0 {
		t.Errorf("Welcome reads signals outside bindings: %v", reads)
	}
}
