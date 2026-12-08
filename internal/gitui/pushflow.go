package gitui

import (
	"context"
	"errors"
	"fmt"

	"github.com/ZerGo0/editor/internal/git"
	"github.com/ZerGo0/editor/internal/settings"
)

const (
	pushTitle               = "Push"
	addRemoteCommand        = "git.addRemote"
	addRemoteLabel          = "Add Remote"
	addNewRemoteLabel       = "Add a new remote..."
	checkoutBranchToPush    = "Please check out a branch to push to a remote."
	forcePushNotAllowed     = "Force push is not allowed"
	forcePushNotAllowedHelp = "Please enable it with the \"git.allowForcePush\" setting."
	forcePushWarning        = "You are about to force push your changes, this can be destructive and could inadvertently overwrite changes made by others."
	areYouSure              = "Are you sure to continue?"
	pushSuccessMessage      = "Successfully pushed."
	skipPublishPromptKey    = "gitui.skipPublishPrompt"
)

type pushKind int

const (
	pushUpstream pushKind = iota
	pushToRemote
	pushTags
	pushFollowTags
)

type pushRequest struct {
	kind  pushKind
	force bool
}

func (g *Git) pushCurrent() {
	g.pushCommand(pushRequest{kind: pushUpstream})
}

func (g *Git) pushCommand(req pushRequest) {
	if len(g.remoteList()) == 0 {
		g.h.NotifyAction(noRemotesToPush, "", addRemoteLabel, func() { g.Run(addRemoteCommand) })
		return
	}
	g.withForceMode(req.force, func(mode git.ForceMode) { g.pushStep(req.kind, mode) })
}

func (g *Git) withForceMode(force bool, run func(git.ForceMode)) {
	if !force {
		run(git.ForceNone)
		return
	}
	s := g.settings.Peek()
	if !s.AllowForcePush {
		g.h.ShowError(forcePushNotAllowed, errors.New(forcePushNotAllowedHelp))
		return
	}
	mode := git.ForceAlways
	switch {
	case s.UseForcePushWithLease && s.UseForcePushIfIncludes:
		mode = git.ForceWithLeaseIfIncludes
	case s.UseForcePushWithLease:
		mode = git.ForceWithLease
	}
	if !s.ConfirmForcePush {
		run(mode)
		return
	}
	g.choose(question{message: forcePushWarning, detail: areYouSure, actions: []string{okLabel, okNeverAskLabel}}, func(i int) {
		if i == confirmNeverAgain {
			g.h.UpdateSetting(settings.GitConfirmForcePush, false)
		}
		run(mode)
	})
}

func (g *Git) pushStep(kind pushKind, mode git.ForceMode) {
	switch kind {
	case pushFollowTags:
		g.startPush(git.PushOptions{FollowTags: true, Force: mode}, false)
		return
	case pushTags:
		g.startPush(git.PushOptions{Tags: true, Force: mode}, false)
		return
	}
	st := g.status()
	if st == nil || st.Detached || st.Branch == "" {
		g.h.Notify(checkoutBranchToPush)
		return
	}
	if kind == pushToRemote {
		g.pickPushRemote(st.Branch, func(remote string) {
			g.startPush(git.PushOptions{Remote: remote, Branch: st.Branch, Force: mode}, false)
		})
		return
	}
	opts := git.PushOptions{Force: mode}
	if t := g.upstreamTarget(); t.remote != "" {
		opts.Remote, opts.Branch = t.remote, st.Branch+":"+t.branch
	}
	g.startPush(opts, true)
}

func (g *Git) startPush(opts git.PushOptions, publishWhenMissing bool) {
	var noUpstream bool
	branch := g.currentBranch()
	g.do(op{
		title:   pushTitle,
		banner:  true,
		network: true,
		run: func(ctx context.Context, r repo, progress func(string)) (git.OpResult, error) {
			opts.Progress = progress
			err := r.Push(ctx, opts)
			noUpstream = publishWhenMissing && errors.Is(err, git.ErrNoUpstream)
			if noUpstream {
				return git.OpResult{}, nil
			}
			return git.OpResult{}, err
		},
		done: func(git.OpResult) {
			if noUpstream {
				g.promptPublish(branch)
				return
			}
			g.pushed()
		},
	})
}

func (g *Git) pushed() {
	if g.settings.Peek().PushSuccessMessage {
		g.h.Notify(pushSuccessMessage)
	}
}

func (g *Git) promptPublish(branch string) {
	var skip bool
	g.h.GlobalState().Load(skipPublishPromptKey, &skip)
	if skip {
		g.publish()
		return
	}
	g.choose(question{
		message: fmt.Sprintf("The branch \"%s\" has no remote branch. Would you like to publish this branch?", branch),
		actions: []string{okLabel, okNeverAskLabel},
	}, func(i int) {
		if i == confirmNeverAgain {
			g.h.GlobalState().Set(skipPublishPromptKey, true)
		}
		g.publish()
	})
}

func (g *Git) publish() {
	st := g.status()
	if st == nil {
		return
	}
	switch len(g.remoteList()) {
	case 0:
		g.h.Notify(noRemotesToPublish)
	case 1:
		g.publishTo(g.remoteList()[0].Name, st.Branch)
	default:
		g.pickPublishRemote(st.Branch, func(remote string) { g.publishTo(remote, st.Branch) })
	}
}

func (g *Git) publishTo(remote, branch string) {
	g.startPush(git.PushOptions{Remote: remote, Branch: branch, SetUpstream: true}, false)
}
