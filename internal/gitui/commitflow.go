package gitui

import (
	"context"
	"errors"
	"strings"

	"github.com/ZerGo0/editor/internal/git"
	"github.com/ZerGo0/editor/internal/settings"
)

const (
	saveAndCommitLabel     = "Save All & Commit Changes"
	commitChangesLabel     = "Commit Changes"
	createEmptyCommitLabel = "Create Empty Commit"
	noChangesToCommit      = "There are no changes to commit."
	commitPromptTitle      = "Please provide a commit message"
	emptyMessageCancelled  = "Commit operation was cancelled due to empty commit message."
	noVerifyNotAllowed     = "Commits without verification are not allowed"
)

const (
	smartCommitAlways = 1
	smartCommitNever  = 2
	confirmNeverAgain = 1
)

var (
	errNoVerifyNotAllowed = errors.New(`Enable them with the "git.allowNoVerifyCommit" setting.`)
	errUserConfig         = errors.New(`Make sure you configure your "user.name" and "user.email" in git.`)
)

type postCommand int

const (
	postDefault postCommand = iota
	postNone
	postPush
	postSync
)

type commitOpts struct {
	all      bool
	amend    bool
	signOff  bool
	noVerify bool
	empty    bool
	post     postCommand
}

type commitRun struct {
	commitOpts
	smart      bool
	noStaged   bool
	noUnstaged bool
	restage    []string
}

func workingChanges(st *git.Status) int {
	return st.CountUnstaged() + st.CountUntracked()
}

func (g *Git) merging() bool {
	return g.opState().Kind == git.StateMerging
}

func (g *Git) startCommit(o commitOpts) {
	st := g.status()
	if !g.ready() || st == nil {
		return
	}
	if reason := g.blocked(op{banner: true}); reason != "" {
		g.h.Notify(reason)
		return
	}
	c := &commitRun{commitOpts: o, smart: g.settings.Peek().SmartCommit, noStaged: st.CountStaged() == 0, noUnstaged: workingChanges(st) == 0}
	if o.empty {
		g.checkNoVerify(c)
		return
	}
	g.promptToSaveFiles(g.settings.Peek().SaveBeforeCommit, commitSavePrompt, func(saved bool, restage []string) {
		if saved {
			c.restage = restage
			c.noUnstaged = c.noUnstaged && !c.noStaged
		}
		g.suggestSmartCommit(c)
	})
}

func (g *Git) suggestSmartCommit(c *commitRun) {
	st := g.status()
	canContinue := (g.merging() || g.rebasing()) && st.CountUnstaged() == 0
	mergeReady := g.merging() && st.CountConflicted() == 0
	apply := func() {
		if c.smart && !c.all {
			c.all = c.noStaged && !mergeReady
		}
		g.checkNoChanges(c)
	}
	if c.noUnstaged || !c.noStaged || c.smart || c.all || c.amend || canContinue || mergeReady {
		apply()
		return
	}
	if !g.settings.Peek().SuggestSmartCommit {
		return
	}
	g.choose(question{
		message: "There are no staged changes to commit.",
		detail:  "Would you like to stage all your changes and commit them directly?",
		actions: []string{"Yes", "Always", "Never"},
	}, func(i int) {
		switch i {
		case smartCommitAlways:
			g.h.UpdateSetting(settings.GitEnableSmartCommit, true)
		case smartCommitNever:
			g.h.UpdateSetting(settings.GitSuggestSmartCommit, false)
			return
		}
		c.smart = true
		apply()
	})
}

func (g *Git) checkNoChanges(c *commitRun) {
	st := g.status()
	onlyUntracked := st.CountUnstaged() == 0
	none := c.noStaged && (c.noUnstaged || !c.all || g.settings.Peek().SmartCommitTracked && onlyUntracked)
	if none && !c.amend && !c.empty && !g.merging() && !g.rebasing() {
		g.h.NotifyAction(noChangesToCommit, "", createEmptyCommitLabel, func() {
			c.empty = true
			g.checkNoVerify(c)
		})
		return
	}
	g.checkNoVerify(c)
}

func (g *Git) checkNoVerify(c *commitRun) {
	switch {
	case !c.noVerify:
	case !g.settings.Peek().AllowNoVerifyCommit:
		g.h.ShowError(noVerifyNotAllowed, errNoVerifyNotAllowed)
		return
	case g.settings.Peek().ConfirmNoVerify:
		g.choose(question{
			message: "You are about to commit your changes without verification, this skips pre-commit hooks and can be undesirable.",
			detail:  "Are you sure to continue?",
			actions: []string{"OK", "OK, Don't Ask Again"},
		}, func(i int) {
			if i == confirmNeverAgain {
				g.h.UpdateSetting(settings.GitConfirmNoVerifyCommit, false)
			}
			g.withMessage(c)
		})
		return
	}
	g.withMessage(c)
}

func (g *Git) withMessage(c *commitRun) {
	msg := g.commit.message.Peek()
	if strings.TrimSpace(msg) == "" {
		msg = ""
	}
	if msg != "" || c.amend || g.settings.Peek().EditorCommitInput {
		g.runCommit(c, msg)
		return
	}
	g.h.Ask(commitPromptTitle, commitLabel, "", func(s string) error {
		if strings.TrimSpace(s) != "" {
			g.runCommit(c, s)
		}
		return nil
	})
}

func (g *Git) runCommit(c *commitRun, msg string) {
	s := g.settings.Peek()
	o := git.CommitOptions{
		Message:    msg,
		Amend:      c.amend,
		SignOff:    c.signOff || s.AlwaysSignOff,
		AllowEmpty: c.empty,
		NoVerify:   c.noVerify,
		GPGSign:    s.CommitSigning,
	}
	if s.EditorCommitInput {
		o.Edit = g.editMessage
	}
	all, tracked, restage, rebase := c.all, s.SmartCommitTracked, c.restage, g.rebasing()
	if !rebase && c.post != postDefault {
		g.commit.post.Set(c.post)
	}
	var aborted bool
	g.do(op{
		title:  commitLabel,
		banner: true,
		run: func(ctx context.Context, r repo, _ func(string)) (git.OpResult, error) {
			if len(restage) > 0 {
				if err := r.StageFiles(ctx, restage...); err != nil {
					return git.OpResult{}, err
				}
			}
			if all {
				if err := r.StageAll(ctx, tracked); err != nil {
					return git.OpResult{}, err
				}
			}
			if rebase {
				return r.Continue(ctx)
			}
			_, err := r.Commit(ctx, o)
			switch {
			case errors.Is(err, git.ErrCommitMessageAborted):
				aborted = true
				return git.OpResult{}, nil
			case errors.Is(err, git.ErrUserConfigMissing):
				return git.OpResult{}, errUserConfig
			}
			return git.OpResult{}, err
		},
		done: func(git.OpResult) {
			g.headChanged()
			switch {
			case aborted:
				g.h.Notify(emptyMessageCancelled)
			case rebase:
			default:
				if msg != "" {
					g.rememberMessage(msg)
					g.commit.message.Set("")
					g.commit.templateUsed = ""
				}
				g.runPostCommit(c.post)
			}
		},
	})
}

func (g *Git) editMessage(path string) bool {
	done := make(chan struct{})
	g.post(func() { g.h.EditCommitMessage(path, func() { close(done) }) })
	select {
	case <-done:
		return true
	case <-g.ctx.Done():
		return false
	}
}

func (g *Git) primaryPost() postCommand {
	if post := g.commit.post.Peek(); post != postDefault {
		return post
	}
	switch g.settings.Peek().PostCommit {
	case PostCommitPush:
		return postPush
	case PostCommitSync:
		return postSync
	}
	return postNone
}

func (g *Git) runPostCommit(post postCommand) {
	if post == postDefault {
		post = g.primaryPost()
	}
	if !g.settings.Peek().RememberPostCommit {
		g.commit.post.Set(postDefault)
	}
	switch post {
	case postPush:
		g.pushCurrent()
	case postSync:
		g.syncChanges()
	}
}

func (g *Git) commitEmpty() {
	run := func() { g.startCommit(commitOpts{empty: true}) }
	if !g.settings.Peek().ConfirmEmptyCommits {
		run()
		return
	}
	g.choose(question{
		message: "Are you sure you want to create an empty commit?",
		actions: []string{"Yes", "Yes, Don't Show Again"},
	}, func(i int) {
		if i == confirmNeverAgain {
			g.h.UpdateSetting(settings.GitConfirmEmptyCommits, false)
		}
		run()
	})
}
