package ghshared_test

import (
	"errors"
	"testing"

	"github.com/ZerGo0/editor/internal/ghshared"
	"github.com/ZerGo0/editor/internal/ghshared/ghtest"
	"github.com/ZerGo0/editor/internal/github"
	"github.com/egoist/mygo/ui"
)

const (
	restorePrefix = "pr"
	restoredID    = "pr/acme/widgets/5"
	restoredText  = "Restored #5"
)

var errOtherRepo = errors.New("This tab belongs to another repository.")

func TestRestoredDetailFollowsTheSession(t *testing.T) {
	h := ghtest.NewFakeHost("/work/widgets", "")
	s := newSession(t, h, ghshared.PhaseLoading, nil)
	repo := github.Remote{}
	var shown []int
	s.RestoreDetails(restorePrefix, func() github.Remote { return repo }, errOtherRepo, func(number int) {
		shown = append(shown, number)
		ghshared.MutedText(restoredText)
	})
	view, ok := h.Restorers[restorePrefix+"/"](restoredID, "")
	if !ok {
		t.Fatal("the detail tab was not restored")
	}
	tt := ui.NewTester(view, ghtest.DetailWidth, ghtest.DetailHeight)
	ghtest.MustHaveText(t, tt, "Loading #5...")

	s.SetPhase(ghshared.PhaseNoRepo, nil)
	tt.Frame()
	ghtest.MustHaveText(t, tt, "No Git repository")

	repo = github.Remote{Host: github.DotComHost, Owner: "other", Name: "thing"}
	s.SetPhase(ghshared.PhaseReady, nil)
	tt.Frame()
	ghtest.MustHaveText(t, tt, "Cannot load #5", errOtherRepo.Error())

	s.SetPhase(ghshared.PhaseLoading, nil)
	repo = github.Remote{Host: github.DotComHost, Owner: "Acme", Name: "Widgets"}
	s.SetPhase(ghshared.PhaseReady, nil)
	tt.Frame()
	ghtest.MustHaveText(t, tt, restoredText)
	if len(shown) != 1 || shown[0] != 5 {
		t.Errorf("show ran with %v, want [5]", shown)
	}

	s.Close()
	tt.Frame()
	if tt.HasText(restoredText) {
		t.Error("the restored detail still shows after the session closed")
	}
	if got := tt.Untracked(); len(got) != 0 {
		t.Errorf("untracked reads: %q", got)
	}
}
