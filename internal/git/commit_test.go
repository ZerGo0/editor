package git

import (
	"context"
	"errors"
	"os"
	"path/filepath"
	"strings"
	"testing"
)

func TestCommit(t *testing.T) {
	t.Parallel()
	repo := newRepo(t)
	ctx := context.Background()
	put(t, repo, "a.txt", "a\n")
	g(t, repo, "add", "a.txt")
	oid, err := repo.Commit(ctx, CommitOptions{Message: "first line\n\nbody text\n"})
	if err != nil {
		t.Fatal(err)
	}
	if oid != g(t, repo, "rev-parse", "HEAD") {
		t.Fatal("returned oid is not HEAD")
	}
	if msg := lastMessage(t, repo); msg != "first line\n\nbody text" {
		t.Fatalf("message %q", msg)
	}

	put(t, repo, "a.txt", "a2\n")
	g(t, repo, "add", "a.txt")
	amended, err := repo.Commit(ctx, CommitOptions{Amend: true})
	if err != nil || amended == oid {
		t.Fatalf("amend without message: %s %v", amended, err)
	}
	if msg := lastMessage(t, repo); msg != "first line\n\nbody text" {
		t.Fatalf("message after --no-edit amend: %q", msg)
	}
	if _, err := repo.Commit(ctx, CommitOptions{Message: "renamed", Amend: true, SignOff: true}); err != nil {
		t.Fatal(err)
	}
	if msg := lastMessage(t, repo); !strings.HasPrefix(msg, "renamed") || !strings.Contains(msg, "Signed-off-by: Ada Lovelace <ada@example.com>") {
		t.Fatalf("message after amend: %q", msg)
	}
	if got := g(t, repo, "rev-list", "--count", "HEAD"); got != "1" {
		t.Fatalf("amend must not add commits: %s", got)
	}
}

func TestCommitErrors(t *testing.T) {
	t.Parallel()
	repo := newRepo(t)
	ctx := context.Background()
	if _, err := repo.Commit(ctx, CommitOptions{Message: "  \n"}); !errors.Is(err, ErrEmptyMessage) {
		t.Fatalf("empty message: %v", err)
	}
	commitFile(t, repo, "a.txt", "a\n", "init")
	_, err := repo.Commit(ctx, CommitOptions{Message: "nothing"})
	var ge *Error
	if !errors.As(err, &ge) || !strings.Contains(ge.Stderr, "nothing to commit") {
		t.Fatalf("nothing to commit: %v", err)
	}
	if _, err := repo.Commit(ctx, CommitOptions{Message: "empty", AllowEmpty: true}); err != nil {
		t.Fatalf("allow empty: %v", err)
	}
}

func TestStageAllAndNoVerify(t *testing.T) {
	t.Parallel()
	repo := newRepo(t)
	ctx := context.Background()
	commitFile(t, repo, "a.txt", "a\n", "init")
	put(t, repo, "a.txt", "a changed\n")
	put(t, repo, "new.txt", "new\n")
	if err := repo.StageAll(ctx, true); err != nil {
		t.Fatal(err)
	}
	st, _ := repo.Status(ctx)
	if got := paths(st.Staged()); !equalStrings(got, []string{"a.txt"}) {
		t.Fatalf("tracked only staged %v", got)
	}
	if err := repo.StageAll(ctx, false); err != nil {
		t.Fatal(err)
	}
	st, _ = repo.Status(ctx)
	if got := paths(st.Staged()); !equalStrings(got, []string{"a.txt", "new.txt"}) {
		t.Fatalf("all staged %v", got)
	}
	hook := filepath.Join(repo.GitDir, "hooks", "pre-commit")
	if err := os.MkdirAll(filepath.Dir(hook), 0o755); err != nil {
		t.Fatal(err)
	}
	if err := os.WriteFile(hook, []byte("#!/bin/sh\nexit 1\n"), 0o755); err != nil {
		t.Fatal(err)
	}
	if _, err := repo.Commit(ctx, CommitOptions{Message: "blocked"}); err == nil {
		t.Fatal("pre-commit hook should block the commit")
	}
	if _, err := repo.Commit(ctx, CommitOptions{Message: "skipped", NoVerify: true}); err != nil {
		t.Fatalf("no-verify: %v", err)
	}
}

func TestCommitWithEditor(t *testing.T) {
	t.Parallel()
	repo := newRepo(t)
	ctx := context.Background()
	commitFile(t, repo, "a.txt", "a\n", "init")
	put(t, repo, "a.txt", "a2\n")
	g(t, repo, "add", "a.txt")
	var opened string
	edit := func(path string) bool {
		opened = path
		return os.WriteFile(path, []byte("from the editor\n# a comment\n"), 0o644) == nil
	}
	if _, err := repo.Commit(ctx, CommitOptions{Edit: edit}); err != nil {
		t.Fatal(err)
	}
	if filepath.Base(opened) != "COMMIT_EDITMSG" {
		t.Fatalf("edited %q", opened)
	}
	if msg := lastMessage(t, repo); msg != "from the editor" {
		t.Fatalf("message %q", msg)
	}
	put(t, repo, "a.txt", "a3\n")
	g(t, repo, "add", "a.txt")
	clear := func(path string) bool { return os.WriteFile(path, nil, 0o644) == nil }
	if _, err := repo.Commit(ctx, CommitOptions{Edit: clear}); !errors.Is(err, ErrCommitMessageAborted) {
		t.Fatalf("cleared message: %v", err)
	}
	hook := filepath.Join(repo.GitDir, "hooks", "pre-commit")
	if err := os.WriteFile(hook, []byte("#!/bin/sh\nexit 1\n"), 0o755); err != nil {
		t.Fatal(err)
	}
	called := false
	if _, err := repo.Commit(ctx, CommitOptions{Edit: func(string) bool { called = true; return true }}); err == nil || called {
		t.Fatalf("a failing hook must stop the commit before the editor: %v, editor called %v", err, called)
	}
}

func TestUndoRootCommit(t *testing.T) {
	t.Parallel()
	repo := newRepo(t)
	ctx := context.Background()
	commitFile(t, repo, "a.txt", "a\n", "init")
	if err := repo.UndoRootCommit(ctx); err != nil {
		t.Fatal(err)
	}
	st, _ := repo.Status(ctx)
	if st.OID != "" || len(st.Staged()) != 0 || len(st.Untracked()) != 1 {
		t.Fatalf("status after undo: %+v", st)
	}
}

func lastMessage(t testing.TB, repo *Repo) string {
	t.Helper()
	return g(t, repo, "log", "-1", "--format=%B")
}
