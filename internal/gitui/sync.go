package gitui

import (
	"context"
	"fmt"
	"strings"

	"github.com/ZerGo0/editor/internal/git"
	"github.com/ZerGo0/editor/internal/settings"
	"github.com/egoist/mygo"
)

const (
	fetchTitle = "Fetch"
	pullTitle  = "Pull"
	syncTitle  = "Sync"

	noRemotesToFetch   = "This repository has no remotes configured to fetch from."
	noRemotesToPull    = "Your repository has no remotes configured to pull from."
	noRemotesToPush    = "Your repository has no remotes configured to push to."
	noRemotesToPublish = "Your repository has no remotes configured to publish to."

	okLabel           = "OK"
	okNeverAskLabel   = "OK, Don't Ask Again"
	okNeverShowLabel  = "OK, Don't Show Again"
	pullAlwaysLabel   = "Always Pull"
	pullOnceLabel     = "Pull"
	pullDeclineLabel  = "Don't Pull"
	pullAlwaysChoice  = 0
	pullOnceChoice    = 1
	replaceTagsLabel  = "Replace Local Tag(s)"
	replaceTagsAlways = "Always Replace Local Tag(s)"
	conflictTagLimit  = 5
	readOnlyPushURL   = "no_push"
)

type remoteBranch struct {
	remote string
	branch string
}

type pullStep func(ctx context.Context, r repo, progress func(string)) (git.OpResult, error)

func (g *Git) upstreamTarget() remoteBranch {
	st := g.status()
	if st == nil || st.Upstream == "" || st.Branch == "" {
		return remoteBranch{}
	}
	for _, r := range g.remoteList() {
		if branch, ok := strings.CutPrefix(st.Upstream, r.Name+"/"); ok {
			return remoteBranch{remote: r.Name, branch: branch}
		}
	}
	remote, branch, _ := strings.Cut(st.Upstream, "/")
	return remoteBranch{remote: remote, branch: branch}
}

func (g *Git) readOnlyRemote(name string) bool {
	for _, r := range g.remoteList() {
		if r.Name == name {
			return r.PushURL == "" || r.PushURL == readOnlyPushURL
		}
	}
	return false
}

func (g *Git) hasRemotes(none string) bool {
	if len(g.remoteList()) > 0 {
		return true
	}
	g.h.Notify(none)
	return false
}

type fetchSpec struct {
	remote string
	all    bool
	prune  bool
}

func (g *Git) fetch() {
	switch len(g.remoteList()) {
	case 0:
		g.h.Notify(noRemotesToFetch)
	case 1:
		g.runFetch(fetchSpec{})
	default:
		g.pickFetchRemote()
	}
}

func (g *Git) fetchPrune() {
	if g.hasRemotes(noRemotesToFetch) {
		g.runFetch(fetchSpec{prune: true})
	}
}

func (g *Git) fetchAll() {
	if g.hasRemotes(noRemotesToFetch) {
		g.runFetch(fetchSpec{all: true})
	}
}

func (g *Git) runFetch(s fetchSpec) {
	prune := s.prune || g.settings.Peek().PruneOnFetch
	g.do(op{
		title:      fetchTitle,
		banner:     true,
		background: true,
		network:    true,
		run: func(ctx context.Context, r repo, progress func(string)) (git.OpResult, error) {
			if s.all {
				return git.OpResult{}, r.FetchAll(ctx, prune, progress)
			}
			return git.OpResult{}, r.Fetch(ctx, s.remote, prune, progress)
		},
	})
}

func (g *Git) pull() {
	g.pullUpstream(false)
}

func (g *Git) pullRebase() {
	g.pullUpstream(true)
}

func (g *Git) pullUpstream(rebase bool) {
	if g.hasRemotes(noRemotesToPull) {
		g.pullFrom(g.upstreamTarget(), rebase)
	}
}

func (g *Git) pullFrom(t remoteBranch, rebase bool) {
	o := g.pullOptions(rebase)
	o.Remote, o.Branch = t.remote, t.branch
	step := g.pullStep(o)
	g.do(op{
		title:  pullTitle,
		banner: true,
		remote: true,
		run: func(ctx context.Context, r repo, progress func(string)) (git.OpResult, error) {
			return step(ctx, r, progress)
		},
		done: func(git.OpResult) { g.headChanged() },
	})
}

func (g *Git) pullStep(o git.PullOptions) pullStep {
	win, branch, s, upstream := g.h.Window(), g.currentBranch(), g.settings.Peek(), g.upstreamTarget().remote
	return func(ctx context.Context, r repo, progress func(string)) (git.OpResult, error) {
		if s.FetchOnPull {
			if err := r.FetchAll(ctx, s.PruneOnFetch, progress); err != nil {
				return git.OpResult{}, err
			}
		}
		if !s.IgnoreRebaseWarning && r.LooksRebased(ctx, branch) {
			switch g.deps.ask(win, rebasedQuestion(branch)) {
			case pullAlwaysChoice:
				g.post(func() { g.h.UpdateSetting(settings.GitIgnoreRebaseWarning, true) })
			case pullOnceChoice:
			default:
				return git.OpResult{}, nil
			}
		}
		o.Progress = progress
		res, err := r.Pull(ctx, o)
		tags := git.TagConflicts(err)
		if len(tags) == 0 {
			return res, err
		}
		remote := o.Remote
		if remote == "" {
			remote = upstream
		}
		if remote == "" || !g.replaceTags(ctx, r, win, remote, tags, s.ReplaceTagsWhenPull) {
			return res, err
		}
		return r.Pull(ctx, o)
	}
}

func rebasedQuestion(branch string) question {
	message := "It looks like the current branch might have been rebased. Are you sure you still want to pull into it?"
	if branch != "" {
		message = fmt.Sprintf("It looks like the current branch \"%s\" might have been rebased. Are you sure you still want to pull into it?", branch)
	}
	return question{message: message, actions: []string{pullAlwaysLabel, pullOnceLabel, pullDeclineLabel}}
}

func (g *Git) replaceTags(ctx context.Context, r repo, win *mygo.Window, remote string, tags []string, always bool) bool {
	if !always {
		names := strings.Join(tags[:min(len(tags), conflictTagLimit)], ", ")
		if len(tags) > conflictTagLimit {
			names = fmt.Sprintf("%s and %d more", names, len(tags)-conflictTagLimit)
		}
		choice := g.deps.ask(win, question{
			message: fmt.Sprintf("Unable to pull from remote repository due to conflicting tag(s): %s. Would you like to resolve the conflict by replacing the local tag(s)?", names),
			actions: []string{replaceTagsLabel, replaceTagsAlways},
		})
		if choice == noChoice {
			return false
		}
		if choice == confirmNeverAgain {
			g.post(func() { g.h.UpdateSetting(settings.GitReplaceTagsWhenPull, true) })
		}
	}
	return r.FetchTags(ctx, remote, tags) == nil
}

func (g *Git) pullFromRemote() {
	remotes := g.remoteList()
	if len(remotes) == 0 {
		g.h.Notify(noRemotesToPull)
		return
	}
	if len(remotes) == 1 {
		g.pickPullBranch(remotes[0].Name)
		return
	}
	choices := make([]pickChoice, 0, len(remotes))
	for _, rm := range remotes {
		if rm.FetchURL != "" {
			choices = append(choices, pickChoice{label: rm.Name, description: rm.FetchURL, run: func() { g.pickPullBranch(rm.Name) }})
		}
	}
	g.openQuickPick("Pick a remote to pull the branch from", choices)
}

func (g *Git) pickPullBranch(remote string) {
	var choices []pickChoice
	for _, b := range g.branchList() {
		if name, ok := strings.CutPrefix(b.Name, remote+"/"); ok && b.Remote {
			choices = append(choices, pickChoice{label: b.Name, run: func() { g.pullFrom(remoteBranch{remote: remote, branch: name}, false) }})
		}
	}
	g.openQuickPick("Pick a branch to pull from", choices)
}

func (g *Git) continueOp() {
	g.do(op{
		title:  "Continue",
		banner: true,
		run: func(ctx context.Context, r repo, _ func(string)) (git.OpResult, error) {
			return r.Continue(ctx)
		},
		done: func(git.OpResult) { g.headChanged() },
	})
}

func (g *Git) skipOp() {
	g.do(op{
		title:  "Skip",
		banner: true,
		run: func(ctx context.Context, r repo, _ func(string)) (git.OpResult, error) {
			return r.Skip(ctx)
		},
		done: func(git.OpResult) { g.headChanged() },
	})
}

func (g *Git) abortOp() {
	g.confirm(question{
		message:     "Abort the " + g.opState().Kind.String() + "?",
		detail:      "The work tree goes back to where it was before the operation started.",
		action:      "Abort",
		destructive: true,
	}, g.runAbort)
}

func (g *Git) runAbort() {
	g.do(op{
		title:  "Abort",
		banner: true,
		run: func(ctx context.Context, r repo, _ func(string)) (git.OpResult, error) {
			return git.OpResult{}, r.Abort(ctx)
		},
		done: func(git.OpResult) { g.headChanged() },
	})
}

func (g *Git) abortRebase() {
	if !g.rebasing() {
		g.h.Notify("No rebase in progress.")
		return
	}
	g.runAbort()
}

func (g *Git) update() {
	step := g.pullStep(g.pullOptions(false))
	prune := g.settings.Peek().PruneOnFetch
	g.do(op{
		title:  "Update Project",
		banner: true,
		remote: true,
		run: func(ctx context.Context, r repo, progress func(string)) (git.OpResult, error) {
			if err := r.FetchAll(ctx, prune, progress); err != nil {
				return git.OpResult{}, err
			}
			return step(ctx, r, progress)
		},
		done: func(git.OpResult) { g.headChanged() },
	})
}

func (g *Git) syncChanges() {
	g.syncWith(g.settings.Peek().RebaseWhenSync)
}

func (g *Git) syncRebase() {
	g.syncWith(true)
}

func (g *Git) syncWith(rebase bool) {
	st := g.status()
	if st == nil {
		return
	}
	if st.Upstream == "" {
		g.pushCommand(pushRequest{})
		return
	}
	t := g.upstreamTarget()
	if !g.settings.Peek().ConfirmSync || g.readOnlyRemote(t.remote) {
		g.runSync(t, rebase)
		return
	}
	g.choose(question{
		message: fmt.Sprintf("This action will pull and push commits from and to \"%s/%s\".", t.remote, t.branch),
		actions: []string{okLabel, okNeverShowLabel},
	}, func(i int) {
		if i == confirmNeverAgain {
			g.h.UpdateSetting(settings.GitConfirmSync, false)
		}
		g.runSync(t, rebase)
	})
}

func (g *Git) runSync(t remoteBranch, rebase bool) {
	st := g.status()
	branch, ahead, followTags := st.Branch, st.Ahead, g.settings.Peek().FollowTagsWhenSync
	push := ahead > 0 && !g.readOnlyRemote(t.remote)
	o := g.pullOptions(rebase)
	o.Remote, o.Branch = t.remote, t.branch
	step := g.pullStep(o)
	g.do(op{
		title:  syncTitle,
		banner: true,
		remote: true,
		run: func(ctx context.Context, r repo, progress func(string)) (git.OpResult, error) {
			res, err := step(ctx, r, progress)
			if err != nil || res.Stopped || !push {
				return res, err
			}
			return res, r.Push(ctx, git.PushOptions{Remote: t.remote, Branch: branch + ":" + t.branch, FollowTags: followTags, Progress: progress})
		},
		done: func(git.OpResult) { g.headChanged() },
	})
}
