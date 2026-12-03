package gitui

import (
	"testing"

	"github.com/ZerGo0/editor/internal/git"
)

const lastCommitMessage = "fix: the last commit"

func TestAmendLoadsTheLastMessageAndRestoresTheDraft(t *testing.T) {
	g, h := newFakeGit(t, &fakeRepo{status: &git.Status{Branch: "main", OID: "c1"}})
	g.commit.message = "chore: template"
	g.commit.templateUsed = g.commit.message
	g.toggleAmend()
	h.drain(t, func() bool { return g.commit.message == lastCommitMessage })
	if got := g.messageWithoutAmend(); got != "chore: template" {
		t.Fatalf("saved message while amending = %q", got)
	}
	g.toggleAmend()
	if g.commit.amend || g.commit.message != "chore: template" {
		t.Fatalf("after amend off: amend %v, message %q", g.commit.amend, g.commit.message)
	}
}

func TestAmendKeepsATypedMessage(t *testing.T) {
	g, _ := newFakeGit(t, &fakeRepo{status: &git.Status{Branch: "main", OID: "c1"}})
	g.commit.message = "fix: typed"
	g.toggleAmend()
	g.commit.message = "fix: edited"
	g.toggleAmend()
	if g.commit.message != "fix: edited" {
		t.Fatalf("message = %q, want the edited text", g.commit.message)
	}
}

func TestAmendNeedsACommit(t *testing.T) {
	g, _ := newFakeGit(t, &fakeRepo{status: &git.Status{Branch: "main"}})
	g.commit.amend = true
	if got := g.commitBlocker(g.snap.status, commitSmart); got != noCommitToAmend {
		t.Fatalf("blocker = %q", got)
	}
}
