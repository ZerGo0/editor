//go:build e2e

package e2e

import (
	"bytes"
	"os"
	"os/exec"
	"path/filepath"
	"strings"
	"testing"
	"time"
)

const reviewCLITimeout = 30 * time.Second

type reviewCLI struct {
	stdout, stderr bytes.Buffer
	done           chan error
}

func startReviewCLI(t *testing.T, app *App, dir string, args ...string) *reviewCLI {
	t.Helper()
	cli := &reviewCLI{done: make(chan error, 1)}
	cmd := exec.Command(appBinary, args...)
	cmd.Dir = dir
	cmd.Env = append(os.Environ(), socketEnv+"=", userDataEnv+"="+app.UserData, runtimeDirEnv+"="+app.runtimeDir)
	cmd.Stdout, cmd.Stderr = &cli.stdout, &cli.stderr
	if err := cmd.Start(); err != nil {
		t.Fatal(err)
	}
	go func() { cli.done <- cmd.Wait() }()
	t.Cleanup(func() { _ = cmd.Process.Kill() })
	return cli
}

func TestReviewSendsFeedbackToTheWaitingCLI(t *testing.T) {
	t.Parallel()
	root := gitProject(t, map[string]string{"main.go": "package main\n"})
	if err := os.WriteFile(filepath.Join(root, "main.go"), []byte("package main\n\nfunc main() {}\n"), 0o644); err != nil {
		t.Fatal(err)
	}
	app := Launch(t, root)
	win := app.WaitWindow(filepath.Base(root))
	app.Idle(win)

	cli := startReviewCLI(t, app, root, "review")

	app.WaitNode(win, "the review tab", RoleLabel("tab", "Review: "+filepath.Base(root)))
	app.WaitNode(win, "the changed file", Label("Diff of main.go"))
	app.Click(win, app.WaitNode(win, "Add Global Comment", RoleLabel("button", "Add Global Comment")), 1)
	app.Type(win, "Explain why main is empty.")
	app.Key(win, "Cmd+Enter")
	app.WaitNode(win, "the saved comment", RoleLabel("button", "Send Feedback"))
	select {
	case err := <-cli.done:
		t.Fatalf("saving a comment ended the review: %v\n%s", err, cli.stdout.String())
	default:
	}
	app.Key(win, "Cmd+Enter")

	select {
	case err := <-cli.done:
		if err != nil {
			t.Fatalf("editor review: %v\n%s", err, cli.stderr.String())
		}
	case <-time.After(reviewCLITimeout):
		t.Fatalf("editor review did not finish\nstdout: %s\nstderr: %s", cli.stdout.String(), cli.stderr.String())
	}
	out := cli.stdout.String()
	for _, want := range []string{"# Code Review Feedback", "**Diff:** Uncommitted changes", "## Global comments", "Explain why main is empty.", "Do not change any code until we have discussed the verdicts"} {
		if !strings.Contains(out, want) {
			t.Errorf("stdout lacks %q:\n%s", want, out)
		}
	}
	app.WaitNode(win, "the final state", Label("Feedback Sent"))
}

func TestAnnotateOfAFileOutsideEveryFolderOpensInTheCurrentWindow(t *testing.T) {
	t.Parallel()
	root := Project(t, map[string]string{"a.txt": "alpha\n"})
	plan := filepath.Join(Project(t, map[string]string{"plan.md": "# Plan\n"}), "plan.md")
	app := Launch(t, root)
	win := app.WaitWindow(filepath.Base(root))
	app.Idle(win)
	windows := len(app.Windows())

	startReviewCLI(t, app, root, "annotate", plan)
	app.WaitNode(win, "the annotate tab in the current window", RoleLabel("tab", "Review: plan.md"))
	if got := len(app.Windows()); got != windows {
		t.Fatalf("windows = %d, want %d", got, windows)
	}
}

func TestReviewOpensInTheWindowOfAFolderInsideTheRepository(t *testing.T) {
	t.Parallel()
	root := gitProject(t, map[string]string{"pkg/main.go": "package main\n"})
	if err := os.WriteFile(filepath.Join(root, "pkg", "main.go"), []byte("package main\n\nfunc main() {}\n"), 0o644); err != nil {
		t.Fatal(err)
	}
	sub := filepath.Join(root, "pkg")
	app := Launch(t, sub)
	win := app.WaitWindow(filepath.Base(sub))
	app.Idle(win)
	windows := len(app.Windows())

	startReviewCLI(t, app, sub, "review")
	app.WaitNode(win, "the review tab in the window of the subfolder", RoleLabel("tab", "Review: "+filepath.Base(root)))
	app.WaitNode(win, "the changed file", func(n Node) bool {
		return strings.HasPrefix(n.Label, "Diff of") && strings.HasSuffix(n.Label, "main.go")
	})
	if got := len(app.Windows()); got != windows {
		t.Fatalf("windows = %d, want %d", got, windows)
	}
}
