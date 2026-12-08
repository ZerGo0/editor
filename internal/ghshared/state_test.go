package ghshared_test

import (
	"errors"
	"testing"

	"github.com/ZerGo0/editor/internal/ghshared"
	"github.com/ZerGo0/editor/internal/ghshared/ghtest"
	"github.com/egoist/mygo/ui"
)

var testWording = ghshared.StateWording{NoRepoDetail: "Open a folder that is a Git repository to see its things.", ErrorTitle: "Cannot load things"}

func newSession(t *testing.T, h *ghtest.FakeHost, phase ghshared.Phase, err error) *ghshared.Session[int] {
	s := ghshared.NewSession[int](h, testWording, nil, nil)
	t.Cleanup(s.Close)
	s.SetPhase(phase, err)
	return &s
}

func stateTester(s *ghshared.Session[int], host string, connect func()) *ui.Tester {
	return ui.NewTester(func() { ghshared.StateView(s.StateMessage(host), connect) }, ghtest.SideWidth, ghtest.SideHeight)
}

func TestStateMessages(t *testing.T) {
	cases := []struct {
		name  string
		phase ghshared.Phase
		host  string
		err   error
		texts []string
	}{
		{"no repo", ghshared.PhaseNoRepo, "", nil, []string{"No Git repository", testWording.NoRepoDetail}},
		{"no remote", ghshared.PhaseNoRemote, "", nil, []string{"No GitHub remote", "git remote add origin"}},
		{"no gh", ghshared.PhaseNoGH, "", nil, []string{"GitHub CLI not found", "Install the GitHub CLI and run gh auth login"}},
		{"not logged in", ghshared.PhaseNotLoggedIn, "github.com", nil, []string{"Sign in to GitHub", "gh auth login", "Copy Command"}},
		{"not logged in on a host", ghshared.PhaseNotLoggedIn, "ghe.example.com", nil, []string{"gh auth login --hostname ghe.example.com"}},
		{"error", ghshared.PhaseError, "", errors.New("boom"), []string{"Cannot load things", "Boom.", "Retry"}},
		{"error without detail", ghshared.PhaseError, "", nil, []string{"Cannot load things", "Something went wrong.", "Retry"}},
		{"connecting", ghshared.PhaseLoading, "", nil, []string{"Connecting to GitHub..."}},
	}
	for _, tc := range cases {
		t.Run(tc.name, func(t *testing.T) {
			s := newSession(t, nil, tc.phase, tc.err)
			ghtest.MustHaveText(t, stateTester(s, tc.host, func() {}), tc.texts...)
		})
	}
}

func TestConnectingSpinnerHasAccessibleName(t *testing.T) {
	tt := stateTester(newSession(t, nil, ghshared.PhaseLoading, nil), "", func() {})
	if _, ok := tt.AccessByRole(ui.RoleProgress, "Connecting to GitHub..."); !ok {
		t.Error("the spinner has no accessible name")
	}
}

func TestStateViewRetryRunsConnect(t *testing.T) {
	connects := 0
	tt := stateTester(newSession(t, nil, ghshared.PhaseNoRepo, nil), "", func() { connects++ })
	ghtest.MustClick(t, tt, "Check Again")
	if connects != 1 {
		t.Errorf("connect ran %d times, want 1", connects)
	}
}

func TestStateViewFollowsThePhase(t *testing.T) {
	s := newSession(t, nil, ghshared.PhaseLoading, nil)
	tt := ui.NewTester(func() {
		ghshared.StateView(func() ghshared.StateMessage { return s.StateMessage("") }, func() {})
	}, ghtest.SideWidth, ghtest.SideHeight)
	ghtest.MustHaveText(t, tt, "Connecting to GitHub...")
	s.SetPhase(ghshared.PhaseError, errors.New("boom"))
	tt.Frame()
	ghtest.MustHaveText(t, tt, "Cannot load things", "Boom.")
	s.SetPhase(ghshared.PhaseNoRepo, nil)
	tt.Frame()
	ghtest.MustHaveText(t, tt, "No Git repository")
	if tt.HasText("Boom.") {
		t.Error("the old error still shows")
	}
	if got := tt.Untracked(); len(got) != 0 {
		t.Errorf("untracked reads: %q", got)
	}
}
