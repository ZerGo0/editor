package ghshared_test

import (
	"testing"

	"github.com/ZerGo0/editor/internal/ghshared"
	"github.com/ZerGo0/editor/internal/ghshared/ghtest"
	"github.com/egoist/mygo/ui"
)

func TestToggleSectionWithArrows(t *testing.T) {
	open := ui.NewSignal(false)
	steps := []struct {
		key  ui.KeyEvent
		took bool
		open bool
	}{
		{ui.KeyEvent{Key: ui.KeyLeft}, false, false},
		{ui.KeyEvent{Key: ui.KeyRight, Mods: ui.Shift}, false, false},
		{ui.KeyEvent{Key: ui.KeyRight}, true, true},
		{ui.KeyEvent{Key: ui.KeyRight}, false, true},
		{ui.KeyEvent{Key: ui.KeyDown}, false, true},
		{ui.KeyEvent{Key: ui.KeyLeft}, true, false},
	}
	for i, st := range steps {
		if took := ghshared.ToggleSectionWithArrows(open, st.key); took != st.took || open.Peek() != st.open {
			t.Errorf("step %d: took %v open %v, want %v %v", i, took, open.Peek(), st.took, st.open)
		}
	}
}

func TestCommentBoxPostsOnlyATextWhenIdle(t *testing.T) {
	draft, busy := ui.NewSignal(""), ui.NewSignal("")
	posts := 0
	tt := ui.NewTester(func() { ghshared.CommentBox(draft, busy.Get, func() { posts++ }) }, ghtest.DetailWidth, ghtest.DetailHeight)
	press := func() {
		t.Helper()
		ghtest.MustClick(t, tt, "Add Comment")
		tt.Frame()
	}
	press()
	draft.Set("  ")
	tt.Frame()
	press()
	if posts != 0 {
		t.Fatalf("posted %d times with a blank draft", posts)
	}
	draft.Set("Thanks!")
	tt.Frame()
	press()
	if posts != 1 {
		t.Fatalf("posted %d times, want 1", posts)
	}
	busy.Set("Posting comment")
	tt.Frame()
	press()
	if posts != 1 {
		t.Errorf("posted while busy: %d times", posts)
	}
	if got := tt.Untracked(); len(got) != 0 {
		t.Errorf("untracked reads: %q", got)
	}
}

func TestCreateFooterFollowsBusyAndBlocked(t *testing.T) {
	busy, blocked := ui.NewSignal(""), ui.NewSignal("Enter a title.")
	creates := 0
	tt := ui.NewTester(func() {
		ui.Row().Children(func() { ghshared.CreateFooter(busy.Get, blocked.Get).OnClick(func() { creates++ }) })
	}, ghtest.DetailWidth, ghtest.DetailHeight)
	ghtest.MustHaveText(t, tt, "Enter a title.")
	ghtest.MustClick(t, tt, "Create")
	blocked.Set("")
	busy.Set("Creating issue")
	tt.Frame()
	ghtest.MustHaveText(t, tt, "Creating issue...")
	if tt.HasText("Enter a title.") {
		t.Error("the blocked reason still shows")
	}
	ghtest.MustClick(t, tt, "Create")
	busy.Set("")
	tt.Frame()
	if tt.HasText("Creating issue...") {
		t.Error("the busy status still shows")
	}
	ghtest.MustClick(t, tt, "Create")
	if creates != 1 {
		t.Errorf("created %d times, want 1 (only when idle and not blocked)", creates)
	}
	if got := tt.Untracked(); len(got) != 0 {
		t.Errorf("untracked reads: %q", got)
	}
}
