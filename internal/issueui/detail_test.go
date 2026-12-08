package issueui

import (
	"testing"
	"time"

	"github.com/ZerGo0/editor/internal/ghshared/ghtest"
	"github.com/ZerGo0/editor/internal/github"
	"github.com/egoist/mygo/ui"
	"github.com/egoist/mygo/ui/markdown/parser"
)

const (
	issueNumber = 5
	issueViewID = "issue/acme/widgets/5"
)

func viewTester(hs *harness, id string) *ui.Tester {
	return hs.h.ViewTester(id, nil)
}

func (hs *harness) seedIssue() {
	issue := testIssue(issueNumber, "Crash on start")
	issue.Milestone = &github.Milestone{Number: 1, Title: "v1"}
	issue.Assignees = []string{"bob"}
	issue.Labels = []github.Label{{Name: "bug", Color: "d73a4a"}}
	issue.Comments = 1
	issue.LinkedPRs = []github.LinkedPR{{Number: 9, Title: "Fix the crash", URL: "https://github.com/acme/widgets/pull/9", State: "open"}}
	hs.be.issues[issueNumber] = issue
	hs.be.comments[issueNumber] = []github.Comment{{ID: "c1", Author: "carol", Body: "I can reproduce this", Created: testNow.Add(-2 * time.Hour)}}
}

func (hs *harness) openDetail(t *testing.T) (*issueData, *ui.Tester) {
	t.Helper()
	hs.seedIssue()
	hs.ready(t)
	hs.i.openIssue(issueNumber, nil)
	d := hs.i.details[issueNumber]
	hs.h.Pump(t, func() bool { return d.st.Peek().loaded })
	return d, viewTester(hs, issueViewID)
}

func TestOpenIssueUsesDocumentedViewID(t *testing.T) {
	hs := newHarness(t)
	hs.seedIssue()
	hs.ready(t)
	hs.i.openIssue(issueNumber, nil)
	if id := hs.h.Opened[0]; id != issueViewID {
		t.Errorf("view id %q", id)
	}
	if title := hs.h.Titles[issueViewID]; title != "Issue #5" {
		t.Errorf("title %q", title)
	}
	hs.h.Pump(t, func() bool { return hs.i.details[issueNumber].st.Peek().loaded })
	if title := hs.h.Titles[issueViewID]; title != "#5 Crash on start" {
		t.Errorf("title after load %q", title)
	}
}

func TestDetailShowsIssue(t *testing.T) {
	hs := newHarness(t)
	d, tt := hs.openDetail(t)
	_ = d
	ghtest.MustHaveText(t, tt, "Crash on start", "#5", "Open", "alice opened this 2d ago", "Milestone", "v1", "Assignees", "bob", "Labels", "bug",
		"Description", "Body of Crash on start", "Linked pull requests", "#9 Fix the crash", "Conversation", "carol", "commented", "2h ago", "I can reproduce this",
		"Add a comment", "Edit", "Close Issue", "Open on GitHub", "Start Working")
	if tt.HasText("Some details could not be loaded:") {
		t.Error("unexpected partial error banner")
	}
}

func TestDetailLoadingAndErrorStates(t *testing.T) {
	hs := newHarness(t)
	hs.seedIssue()
	hs.ready(t)
	gate := make(chan struct{})
	hs.be.with(func() { hs.be.gate["GetIssue"] = gate })
	hs.i.openIssue(issueNumber, nil)
	tt := viewTester(hs, issueViewID)
	ghtest.MustHaveText(t, tt, "Loading #5...")
	if _, ok := tt.AccessByRole(ui.RoleProgress, "Loading #5..."); !ok {
		t.Error("the spinner has no accessible name")
	}
	hs.be.with(func() { delete(hs.be.gate, "GetIssue") })
	close(gate)
	hs.h.Pump(t, func() bool { return hs.i.details[issueNumber].st.Peek().loaded })

	hs2 := newHarness(t)
	hs2.seedIssue()
	hs2.be.errs["GetIssue"] = errBoom
	hs2.ready(t)
	hs2.i.openIssue(issueNumber, nil)
	d := hs2.i.details[issueNumber]
	hs2.h.Pump(t, func() bool { return d.st.Peek().err != nil })
	tt2 := viewTester(hs2, issueViewID)
	ghtest.MustHaveText(t, tt2, "Cannot load #5", "boom", "Retry")
	delete(hs2.be.errs, "GetIssue")
	ghtest.MustClick(t, tt2, "Retry")
	hs2.h.Pump(t, func() bool { return d.st.Peek().loaded })
	tt2.Frame()
	ghtest.MustHaveText(t, tt2, "Crash on start")
}

func TestDetailPartialFailureKeepsIssueAndOffersRetry(t *testing.T) {
	hs := newHarness(t)
	hs.be.errs["IssueComments"] = errBoom
	_, tt := hs.openDetail(t)
	ghtest.MustHaveText(t, tt, "Some details could not be loaded:", "comments: Boom.", "Crash on start")
}

func TestDetailPreloadShowsListDataImmediately(t *testing.T) {
	hs := newHarness(t)
	hs.seedIssue()
	hs.ready(t)
	preload := testIssue(issueNumber, "From the list")
	hs.i.openIssue(issueNumber, &preload)
	if title := hs.h.Titles[issueViewID]; title != "#5 From the list" {
		t.Errorf("title %q", title)
	}
	ghtest.MustHaveText(t, viewTester(hs, issueViewID), "From the list")
}

func TestCloseAndReopen(t *testing.T) {
	hs := newHarness(t)
	d, tt := hs.openDetail(t)
	ghtest.MustClick(t, tt, "Close Issue")
	hs.h.Pump(t, func() bool { return !isOpen(d.st.Peek().issue) && d.busy.Peek() == "" })
	tt.Frame()
	if len(hs.be.edits) != 1 || hs.be.edits[0].State == nil || *hs.be.edits[0].State != github.StateClosed {
		t.Fatalf("edits %+v", hs.be.edits)
	}
	ghtest.MustHaveText(t, tt, "Closed", "Reopen Issue")
	if len(d.st.Peek().issue.LinkedPRs) != 1 {
		t.Error("linked pull requests were lost after the edit")
	}
	ghtest.MustClick(t, tt, "Reopen Issue")
	hs.h.Pump(t, func() bool { return isOpen(d.st.Peek().issue) && d.busy.Peek() == "" })
	if got := hs.h.LastNotice(); got != "Reopened #5" {
		t.Errorf("notice %q", got)
	}
}

func TestCloseFailureShowsError(t *testing.T) {
	hs := newHarness(t)
	d, tt := hs.openDetail(t)
	hs.be.with(func() { hs.be.errs["EditIssue"] = errBoom })
	ghtest.MustClick(t, tt, "Close Issue")
	hs.h.Pump(t, func() bool { return d.busy.Peek() == "" && hs.h.LastError() != "" })
	if !isOpen(d.st.Peek().issue) {
		t.Error("the issue changed although the edit failed")
	}
}

func TestEditTitleAndBody(t *testing.T) {
	hs := newHarness(t)
	d, tt := hs.openDetail(t)
	ghtest.MustClick(t, tt, "Edit")
	tt.Frame()
	ghtest.MustHaveText(t, tt, "Save", "Cancel")
	if d.editTitle.Peek() != "Crash on start" || d.editBody.Peek() != "Body of Crash on start" {
		t.Fatalf("edit fields %q %q", d.editTitle, d.editBody)
	}
	d.editTitle.Set("  New title ")
	d.editBody.Set("New body")
	tt.Frame()
	ghtest.MustClick(t, tt, "Save")
	hs.h.Pump(t, func() bool { return !d.editing.Peek() })
	if len(hs.be.edits) != 1 || *hs.be.edits[0].Title != "New title" || *hs.be.edits[0].Body != "New body" {
		t.Fatalf("edits %+v", hs.be.edits)
	}
	if hs.h.Titles[issueViewID] != "#5 New title" {
		t.Errorf("tab title %q", hs.h.Titles[issueViewID])
	}
	tt.Frame()
	ghtest.MustHaveText(t, tt, "New title", "New body")
}

func TestEditValidationAndCancel(t *testing.T) {
	hs := newHarness(t)
	d, tt := hs.openDetail(t)
	ghtest.MustClick(t, tt, "Edit")
	d.editTitle.Set(" ")
	tt.Frame()
	ghtest.MustClick(t, tt, "Save")
	tt.Frame()
	ghtest.MustHaveText(t, tt, "Enter a title.")
	if len(hs.be.edits) != 0 {
		t.Error("an invalid edit was sent")
	}
	d.editTitle.Set(d.st.Peek().issue.Title)
	d.editBody.Set(d.st.Peek().issue.Body)
	tt.Frame()
	ghtest.MustClick(t, tt, "Save")
	if d.editing.Peek() || len(hs.be.edits) != 0 {
		t.Errorf("an unchanged edit must close without a request: editing %v edits %v", d.editing.Peek(), hs.be.edits)
	}
	ghtest.MustClick(t, tt, "Edit")
	ghtest.MustClick(t, tt, "Cancel")
	if d.editing.Peek() {
		t.Error("cancel kept the edit form")
	}
}

func TestPostComment(t *testing.T) {
	hs := newHarness(t)
	d, tt := hs.openDetail(t)
	if a, ok := tt.AccessByRole(ui.RoleButton, "Add Comment"); !ok || !a.Disabled {
		t.Errorf("empty comment must disable the button: %+v %v", a, ok)
	}
	d.draft.Set("  Thanks!  ")
	tt.Frame()
	ghtest.MustClick(t, tt, "Add Comment")
	hs.h.Pump(t, func() bool { return len(d.st.Peek().comments) == 2 })
	if hs.be.commented != "Thanks!" || d.draft.Peek() != "" || d.st.Peek().issue.Comments != 2 {
		t.Errorf("commented %q draft %q count %d", hs.be.commented, d.draft, d.st.Peek().issue.Comments)
	}
	tt.Frame()
	ghtest.MustHaveText(t, tt, "Thanks!")
}

func TestPostCommentFailureKeepsDraft(t *testing.T) {
	hs := newHarness(t)
	d, tt := hs.openDetail(t)
	hs.be.with(func() { hs.be.errs["AddIssueComment"] = errBoom })
	d.draft.Set("Hello")
	tt.Frame()
	ghtest.MustClick(t, tt, "Add Comment")
	hs.h.Pump(t, func() bool { return d.busy.Peek() == "" && hs.h.LastError() != "" })
	if d.draft.Peek() != "Hello" || len(d.st.Peek().comments) != 1 {
		t.Errorf("draft %q comments %d", d.draft, len(d.st.Peek().comments))
	}
}

func TestOpenOnGitHubAndLinkedPullRequest(t *testing.T) {
	hs := newHarness(t)
	_, tt := hs.openDetail(t)
	ghtest.MustClick(t, tt, "Open on GitHub")
	ghtest.MustClick(t, tt, "Open pull request #9")
	urls := tt.OpenedURLs()
	if len(urls) != 2 || urls[0] != "https://github.com/acme/widgets/issues/5" || urls[1] != "https://github.com/acme/widgets/pull/9" {
		t.Errorf("opened %v", urls)
	}
}

func TestDetailAccessibility(t *testing.T) {
	hs := newHarness(t)
	_, tt := hs.openDetail(t)
	for _, a := range tt.AccessAll() {
		if a.Role == ui.RoleButton && a.Name == "" {
			t.Errorf("a button at %v has no name", a.Bounds)
		}
	}
	for _, name := range []string{"Comment", "Refresh"} {
		if _, ok := tt.AccessNamed(name); !ok {
			t.Errorf("no accessible element %q", name)
		}
	}
	if reads := tt.Untracked(); len(reads) != 0 {
		t.Errorf("untracked reads %v", reads)
	}
}

func TestResolveReferences(t *testing.T) {
	hs := newHarness(t)
	hs.ready(t)
	tests := []struct {
		in   parser.Inline
		want string
		ok   bool
	}{
		{parser.Inline{Kind: parser.Mention, Text: "@octocat"}, "https://github.com/octocat", true},
		{parser.Inline{Kind: parser.Mention, Text: "@acme/docs"}, "", false},
		{parser.Inline{Kind: parser.Reference, Text: "#12"}, "https://github.com/acme/widgets/issues/12", true},
		{parser.Inline{Kind: parser.Reference, Text: "other/thing#3"}, "https://github.com/other/thing/issues/3", true},
		{parser.Inline{Kind: parser.Text, Text: "plain"}, "", false},
	}
	for _, tt := range tests {
		got, ok := hs.i.resolveReference(tt.in)
		if got != tt.want || ok != tt.ok {
			t.Errorf("resolve(%q) = %q, %v; want %q, %v", tt.in.Text, got, ok, tt.want, tt.ok)
		}
	}
}

func TestOpenLinkOnlyOpensWebAddresses(t *testing.T) {
	hs := newHarness(t)
	hs.ready(t)
	for _, u := range []string{"javascript:alert(1)", "file:///etc/passwd", "relative/path", "https://"} {
		hs.i.openLink(u)
	}
	if len(hs.urls) != 0 {
		t.Errorf("opened %v", hs.urls)
	}
	hs.i.openLink("https://example.com/x")
	if len(hs.urls) != 1 {
		t.Errorf("opened %v", hs.urls)
	}
}

func TestStaleDetailResultIsIgnored(t *testing.T) {
	hs := newHarness(t)
	hs.seedIssue()
	hs.ready(t)
	d := hs.i.dataFor(issueNumber)
	gate := make(chan struct{})
	hs.be.with(func() { hs.be.gate["GetIssue"] = gate })
	hs.i.loadDetail(d)
	hs.be.with(func() {
		delete(hs.be.gate, "GetIssue")
		newer := hs.be.issues[issueNumber]
		newer.Title = "Newer title"
		hs.be.issues[issueNumber] = newer
	})
	hs.i.loadDetail(d)
	hs.h.Pump(t, func() bool { return d.st.Peek().loaded })
	close(gate)
	hs.h.Drain()
	if d.st.Peek().issue.Title != "Newer title" {
		t.Errorf("title %q", d.st.Peek().issue.Title)
	}
}
