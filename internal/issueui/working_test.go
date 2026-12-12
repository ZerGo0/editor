package issueui

import (
	"slices"
	"testing"

	"github.com/ZerGo0/editor/internal/ghshared"
	"github.com/ZerGo0/editor/internal/ghshared/ghtest"
	"github.com/ZerGo0/editor/internal/git"
	"github.com/ZerGo0/editor/internal/github"
	"github.com/egoist/mygo/ui"
)

func (hs *harness) readyWithIssue(t *testing.T) {
	t.Helper()
	hs.seedIssue()
	hs.ready(t)
}

func (hs *harness) startIssue(t *testing.T, number int) {
	t.Helper()
	hs.i.startWorking(number, nil)
	hs.h.Pump(t, func() bool { return hs.i.working.busy.Peek() == "" })
}

func TestStartWorkingActionAsksForNumber(t *testing.T) {
	hs := newHarness(t)
	hs.readyWithIssue(t)
	hs.i.Run(ActionStartWorking)
	if len(hs.h.Asks) != 1 || hs.h.Asks[0].Title != "Start Working on Issue" {
		t.Fatalf("asks %+v", hs.h.Asks)
	}
	if err := hs.h.Asks[0].Submit("nope"); err != errBadIssueNumber {
		t.Errorf("error %v", err)
	}
	if err := hs.h.Asks[0].Submit("#5"); err != nil {
		t.Fatal(err)
	}
	hs.h.Pump(t, func() bool { return hs.i.work.Peek().Active != nil })
}

func TestStartWorkingUsesSelectedIssue(t *testing.T) {
	hs := newHarness(t)
	hs.readyWithIssue(t)
	issue := hs.be.issues[issueNumber]
	side := hs.i.side.Peek()
	first := side.sections[0]
	first.Update(func(d *sectionData) { d.Items, d.Loaded = []github.Issue{issue}, true })
	side.selected.Set(sideRow{kind: rowIssue, sec: first, issue: issue}.key())
	hs.i.Run(ActionStartWorking)
	if len(hs.h.Asks) != 0 {
		t.Fatalf("asked although an issue is selected: %+v", hs.h.Asks)
	}
	hs.h.Pump(t, func() bool { return hs.i.work.Peek().Active != nil })
	if hs.be.Count("GetIssue") != 0 {
		t.Error("the selected issue was fetched again")
	}
}

func TestStartWorkingAssignsCreatesBranchAndTracksIssue(t *testing.T) {
	hs := newHarness(t)
	hs.readyWithIssue(t)
	hs.startIssue(t, issueNumber)
	active := hs.i.work.Peek().Active
	if active == nil || active.Number != 5 || active.Branch != "me/issue5" || active.Base != "main" || active.Title != "Crash on start" {
		t.Fatalf("active %+v", active)
	}
	if !slices.Contains(hs.local.called(), "CreateBranch:me/issue5::true") {
		t.Errorf("git calls %v", hs.local.called())
	}
	if len(hs.be.edits) != 1 || !slices.Equal(*hs.be.edits[0].Assignees, []string{"bob", "me"}) {
		t.Errorf("edits %+v", hs.be.edits)
	}
	if got := hs.h.LastNotice(); got != "Working on #5 in branch me/issue5" {
		t.Errorf("notice %q", got)
	}
	if got := hs.i.CommitTemplate(); got != "Crash on start\nFixes #5" {
		t.Errorf("commit template %q", got)
	}
	saved, err := loadWork(hs.h.UserData, hs.i.repo)
	if err != nil || saved.Active == nil || saved.Active.Branch != "me/issue5" {
		t.Errorf("saved %+v %v", saved, err)
	}
	if d := hs.i.details[issueNumber]; d != nil {
		t.Error("starting must not create a detail entry")
	}
}

func TestStartWorkingWithoutAssigning(t *testing.T) {
	hs := newHarness(t)
	hs.readyWithIssue(t)
	settings := DefaultSettings()
	settings.AssignWhenWorking = false
	hs.i.SetSettings(settings)
	hs.startIssue(t, issueNumber)
	if hs.be.Count("EditIssue") != 0 || hs.i.work.Peek().Active == nil {
		t.Errorf("edit calls %d active %v", hs.be.Count("EditIssue"), hs.i.work.Peek().Active)
	}
}

func TestStartWorkingAlreadyAssignedSkipsEdit(t *testing.T) {
	hs := newHarness(t)
	hs.readyWithIssue(t)
	hs.be.with(func() {
		issue := hs.be.issues[issueNumber]
		issue.Assignees = []string{"me"}
		hs.be.issues[issueNumber] = issue
	})
	hs.startIssue(t, issueNumber)
	if hs.be.Count("EditIssue") != 0 {
		t.Error("assigned although already assigned")
	}
}

func TestStartWorkingAssignFailureIsAWarning(t *testing.T) {
	hs := newHarness(t)
	hs.readyWithIssue(t)
	hs.be.errs["EditIssue"] = errBoom
	hs.startIssue(t, issueNumber)
	if hs.i.work.Peek().Active == nil {
		t.Fatal("work did not start")
	}
	if got := hs.h.LastNotice(); got != "Working on #5 in branch me/issue5. Could not assign you: Boom." {
		t.Errorf("notice %q", got)
	}
}

func TestStartWorkingCustomTemplates(t *testing.T) {
	hs := newHarness(t)
	hs.readyWithIssue(t)
	settings := DefaultSettings()
	settings.IssueBranchTitle = "feature/${issueNumber}-${sanitizedIssueTitle}"
	settings.WorkingIssueFormatSCM = "${issueNumberLabel}: ${issueTitle} (${user})"
	hs.i.SetSettings(settings)
	hs.startIssue(t, issueNumber)
	if hs.i.work.Peek().Active.Branch != "feature/5-crash-on-start" {
		t.Errorf("branch %q", hs.i.work.Peek().Active.Branch)
	}
	if got := hs.i.CommitTemplate(); got != "#5: Crash on start (me)" {
		t.Errorf("commit template %q", got)
	}
}

func TestStartWorkingChecksOutExistingBranches(t *testing.T) {
	hs := newHarness(t)
	hs.readyWithIssue(t)
	hs.local.branches = append(hs.local.branches, git.Branch{Name: "me/issue5"})
	hs.startIssue(t, issueNumber)
	if !slices.Contains(hs.local.called(), "Checkout:me/issue5") {
		t.Errorf("git calls %v", hs.local.called())
	}

	hs2 := newHarness(t)
	hs2.readyWithIssue(t)
	hs2.local.branches = append(hs2.local.branches, git.Branch{Name: "origin/me/issue5", Remote: true})
	hs2.startIssue(t, issueNumber)
	if !slices.Contains(hs2.local.called(), "CheckoutNewTracking:origin/me/issue5") {
		t.Errorf("git calls %v", hs2.local.called())
	}

	hs3 := newHarness(t)
	hs3.readyWithIssue(t)
	hs3.local.status.Branch = "me/issue5"
	hs3.startIssue(t, issueNumber)
	for _, call := range hs3.local.called() {
		if call != "Remotes" && call != "Status" && call != "Branches" {
			t.Errorf("unexpected git call %q while already on the branch", call)
		}
	}
	if hs3.i.work.Peek().Active == nil {
		t.Error("work did not start")
	}
}

func TestStartWorkingReusesBranchWithOtherCase(t *testing.T) {
	tests := []struct {
		name, current, wantCall string
		branches                []git.Branch
	}{
		{name: "local", wantCall: "Checkout:Me/issue5", branches: []git.Branch{{Name: "Me/issue5"}}},
		{name: "exact match first", wantCall: "Checkout:me/issue5", branches: []git.Branch{{Name: "Me/issue5"}, {Name: "me/issue5"}}},
		{name: "remote", wantCall: "CheckoutNewTracking:origin/Me/issue5", branches: []git.Branch{{Name: "origin/Me/issue5", Remote: true}}},
		{name: "current", current: "Me/issue5"},
	}
	for _, tt := range tests {
		t.Run(tt.name, func(t *testing.T) {
			hs := newHarness(t)
			hs.readyWithIssue(t)
			hs.local.branches = append(hs.local.branches, tt.branches...)
			if tt.current != "" {
				hs.local.status.Branch = tt.current
			}
			hs.startIssue(t, issueNumber)
			calls := hs.local.called()
			if tt.wantCall != "" && !slices.Contains(calls, tt.wantCall) {
				t.Errorf("git calls %v, want %q", calls, tt.wantCall)
			}
			if slices.Contains(calls, "CreateBranch:me/issue5::true") {
				t.Errorf("created a second branch: %v", calls)
			}
			want := "Me/issue5"
			if tt.wantCall == "Checkout:me/issue5" {
				want = "me/issue5"
			}
			if active := hs.i.work.Peek().Active; active == nil || active.Branch != want {
				t.Errorf("active %+v, want branch %q", active, want)
			}
		})
	}
}

func TestStartWorkingLinkedBranch(t *testing.T) {
	hs := newHarness(t)
	hs.readyWithIssue(t)
	settings := DefaultSettings()
	settings.LinkBranchOnGitHub = true
	hs.i.SetSettings(settings)
	hs.startIssue(t, issueNumber)
	if len(hs.be.linked) != 1 || hs.be.linked[0] != "5:me/issue5:abc123" {
		t.Errorf("linked %v", hs.be.linked)
	}
	calls := hs.local.called()
	if !slices.Contains(calls, "Fetch:origin") || !slices.Contains(calls, "CheckoutNewTracking:origin/me/issue5") {
		t.Errorf("git calls %v", calls)
	}
}

func TestStartWorkingLinkedBranchUsesDefaultBranchWhenHeadIsUnpushed(t *testing.T) {
	hs := newHarness(t)
	hs.local.outgoing = []git.Commit{{OID: "abc123"}}
	hs.readyWithIssue(t)
	settings := DefaultSettings()
	settings.LinkBranchOnGitHub = true
	hs.i.SetSettings(settings)
	hs.startIssue(t, issueNumber)
	if len(hs.be.linked) != 1 || hs.be.linked[0] != "5:me/issue5:" {
		t.Errorf("linked %v", hs.be.linked)
	}
}

func TestStartWorkingLinkedBranchFailureFallsBackToLocal(t *testing.T) {
	hs := newHarness(t)
	hs.readyWithIssue(t)
	hs.be.errs["CreateLinkedBranch"] = errBoom
	settings := DefaultSettings()
	settings.LinkBranchOnGitHub = true
	hs.i.SetSettings(settings)
	hs.startIssue(t, issueNumber)
	if hs.i.work.Peek().Active == nil || !slices.Contains(hs.local.called(), "CreateBranch:me/issue5::true") {
		t.Errorf("active %v calls %v", hs.i.work.Peek().Active, hs.local.called())
	}
	if got := hs.h.LastNotice(); got != "Working on #5 in branch me/issue5. Could not create the linked branch: Boom." {
		t.Errorf("notice %q", got)
	}
}

func TestStartWorkingGitFailureShowsError(t *testing.T) {
	hs := newHarness(t)
	hs.readyWithIssue(t)
	hs.local.errs["CreateBranch"] = errBoom
	hs.startIssue(t, issueNumber)
	if hs.i.work.Peek().Active != nil || hs.h.LastError() == "" {
		t.Errorf("active %v error %q", hs.i.work.Peek().Active, hs.h.LastError())
	}
	if hs.i.CommitTemplate() != "" {
		t.Error("commit template without a working issue")
	}
}

func TestStartWorkingTwiceNotifies(t *testing.T) {
	hs := newHarness(t)
	hs.readyWithIssue(t)
	hs.startIssue(t, issueNumber)
	hs.i.startWorking(issueNumber, nil)
	if got := hs.h.LastNotice(); got != "You are already working on #5." {
		t.Errorf("notice %q", got)
	}
}

func TestStartWorkingUnknownIssueShowsError(t *testing.T) {
	hs := newHarness(t)
	hs.readyWithIssue(t)
	hs.startIssue(t, 404)
	if hs.i.work.Peek().Active != nil || hs.h.LastError() == "" {
		t.Errorf("active %v error %q", hs.i.work.Peek().Active, hs.h.LastError())
	}
}

func TestStopWorkingSwitchesBack(t *testing.T) {
	hs := newHarness(t)
	hs.readyWithIssue(t)
	hs.startIssue(t, issueNumber)
	hs.i.Run(ActionStopWorking)
	hs.h.Pump(t, func() bool { return hs.i.work.Peek().Active == nil })
	if !slices.Contains(hs.local.called(), "Checkout:main") {
		t.Errorf("git calls %v", hs.local.called())
	}
	if hs.i.CommitTemplate() != "" || len(hs.i.work.Peek().Recent) != 1 || hs.i.work.Peek().Recent[0].Number != 5 {
		t.Errorf("work %+v", hs.i.work)
	}
	if got := hs.h.LastNotice(); got != "Stopped working on #5" {
		t.Errorf("notice %q", got)
	}
	saved, _ := loadWork(hs.h.UserData, hs.i.repo)
	if saved.Active != nil || len(saved.Recent) != 1 {
		t.Errorf("saved %+v", saved)
	}
}

func TestStopWorkingWithoutIssueNotifies(t *testing.T) {
	hs := newHarness(t)
	hs.ready(t)
	hs.i.Run(ActionStopWorking)
	if got := hs.h.LastNotice(); got != "You are not working on an issue." {
		t.Errorf("notice %q", got)
	}
}

func TestStopWorkingSwitchBackFailureStillStops(t *testing.T) {
	hs := newHarness(t)
	hs.readyWithIssue(t)
	hs.startIssue(t, issueNumber)
	hs.local.errs["Checkout"] = errBoom
	hs.i.stopWorking()
	hs.h.Pump(t, func() bool { return hs.i.work.Peek().Active == nil })
	if hs.h.LastError() == "" {
		t.Error("the failed switch was not reported")
	}
}

func TestStopWorkingStaysOnBranchWhenAlreadyElsewhere(t *testing.T) {
	hs := newHarness(t)
	hs.readyWithIssue(t)
	hs.startIssue(t, issueNumber)
	hs.local.setBranch("other")
	hs.i.stopWorking()
	hs.h.Pump(t, func() bool { return hs.i.work.Peek().Active == nil })
	if slices.Contains(hs.local.called(), "Checkout:main") {
		t.Error("switched although the user was on another branch")
	}
}

func TestContinueWorking(t *testing.T) {
	hs := newHarness(t)
	hs.readyWithIssue(t)
	hs.i.Run(ActionContinueWorking)
	if got := hs.h.LastNotice(); got != "No earlier issue to continue. Start working on an issue first." {
		t.Errorf("notice %q", got)
	}
	hs.startIssue(t, issueNumber)
	hs.i.stopWorking()
	hs.h.Pump(t, func() bool { return hs.i.work.Peek().Active == nil })
	hs.i.Run(ActionContinueWorking)
	ask := hs.h.Asks[len(hs.h.Asks)-1]
	if ask.Title != "Continue Working on Issue" || ask.Value != "5" {
		t.Fatalf("ask %+v", ask)
	}
	if err := ask.Submit("6"); err == nil {
		t.Error("an issue never worked on must be refused")
	}
	if err := ask.Submit("5"); err != nil {
		t.Fatal(err)
	}
	hs.h.Pump(t, func() bool { return hs.i.work.Peek().Active != nil })
	if hs.i.work.Peek().Active.Branch != "me/issue5" || hs.local.status.Branch != "me/issue5" {
		t.Errorf("active %+v branch %s", hs.i.work.Peek().Active, hs.local.status.Branch)
	}
	hs.i.Run(ActionContinueWorking)
	if got := hs.h.LastNotice(); got != "You are already working on #5." {
		t.Errorf("notice %q", got)
	}
}

func TestRefreshReconnectsWhenRemoteIsRemoved(t *testing.T) {
	t.Parallel()
	hs := newHarness(t)
	hs.ready(t)
	hs.local.remotes = nil
	hs.i.refresh()
	hs.h.Pump(t, func() bool { return hs.i.Phase() == ghshared.PhaseNoRemote })
}

func TestBranchChangedStopsTracking(t *testing.T) {
	hs := newHarness(t)
	hs.readyWithIssue(t)
	hs.startIssue(t, issueNumber)
	hs.i.BranchChanged()
	hs.h.Drain()
	if hs.i.work.Peek().Active == nil {
		t.Fatal("tracking stopped although the branch did not change")
	}
	hs.local.setBranch("elsewhere")
	hs.i.BranchChanged()
	hs.h.Pump(t, func() bool { return hs.i.work.Peek().Active == nil })
	if len(hs.i.work.Peek().Recent) != 1 {
		t.Errorf("recent %+v", hs.i.work.Peek().Recent)
	}
}

func TestWorkingStateSurvivesRestart(t *testing.T) {
	hs := newHarness(t)
	hs.readyWithIssue(t)
	hs.startIssue(t, issueNumber)

	again := NewWith(hs.h, hs.env)
	t.Cleanup(again.Close)
	hs.h.Pump(t, func() bool { return again.Phase() == ghshared.PhaseReady })
	if again.work.Peek().Active == nil || again.work.Peek().Active.Number != 5 || again.CommitTemplate() != "Crash on start\nFixes #5" {
		t.Errorf("restored %+v", again.work)
	}

	hs.local.setBranch("other")
	third := NewWith(hs.h, hs.env)
	t.Cleanup(third.Close)
	hs.h.Pump(t, func() bool { return third.Phase() == ghshared.PhaseReady })
	if third.work.Peek().Active != nil || len(third.work.Peek().Recent) != 1 {
		t.Errorf("a branch switch outside the editor must end the tracking: %+v", third.work)
	}
}

func TestStatusItems(t *testing.T) {
	hs := newHarness(t)
	hs.readyWithIssue(t)
	tt := ghtest.StatusTester(hs.i.StatusItems)
	if len(tt.Texts()) != 0 {
		t.Errorf("status shows %q without a working issue", tt.Texts())
	}
	hs.startIssue(t, issueNumber)
	tt.Frame()
	ghtest.MustHaveText(t, tt, "#5")
	if _, ok := tt.AccessByRole(ui.RoleButton, "Working on issue #5"); !ok {
		t.Error("status item has no accessible name")
	}
	ghtest.MustClick(t, tt, "#5")
	if hs.h.Opened[len(hs.h.Opened)-1] != issueViewID {
		t.Errorf("opened %v", hs.h.Opened)
	}
}

func TestDetailWorkingButtons(t *testing.T) {
	hs := newHarness(t)
	d, tt := hs.openDetail(t)
	_ = d
	ghtest.MustHaveText(t, tt, "Start Working")
	ghtest.MustClick(t, tt, "Start Working")
	hs.h.Pump(t, hs.workStarted)
	tt.Frame()
	ghtest.MustHaveText(t, tt, "Stop Working")
	ghtest.MustClick(t, tt, "Stop Working")
	hs.h.Pump(t, func() bool { return hs.i.work.Peek().Active == nil })
	tt.Frame()
	ghtest.MustHaveText(t, tt, "Continue Working")
	ghtest.MustClick(t, tt, "Continue Working")
	hs.h.Pump(t, hs.workStarted)
	if d.st.Peek().issue.Assignees[len(d.st.Peek().issue.Assignees)-1] != "me" {
		t.Errorf("assignees %v", d.st.Peek().issue.Assignees)
	}
}

func TestIssueMenuStartsWorking(t *testing.T) {
	hs := newHarness(t)
	hs.seedIssue()
	hs.be.pages[queryAssigned] = []github.IssuePage{{Total: 1, Issues: []github.Issue{hs.be.issues[issueNumber]}}}
	hs.ready(t)
	tt := sideTester(hs.i)
	hs.sectionLoaded(t, 0)
	tt.Frame()
	if err := tt.RightClick("Crash on start, #5 by alice"); err != nil {
		t.Fatal(err)
	}
	if err := tt.ChooseMenuItem("Start Working"); err != nil {
		t.Fatal(err)
	}
	hs.h.Pump(t, func() bool { return hs.i.work.Peek().Active != nil })
}

func (hs *harness) workStarted() bool {
	return hs.i.work.Peek().Active != nil && hs.i.working.busy.Peek() == ""
}
