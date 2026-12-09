package gitui

import (
	"context"
	"fmt"
	"path/filepath"
	"regexp"
	"strings"

	"github.com/ZerGo0/editor/internal/git"
)

const (
	dirtyMarker       = "commit your changes or stash them"
	notMergedMarker   = "not fully merged"
	defaultRemoteName = "origin"
	headsPrefix       = "refs/heads/"
	tagsPrefix        = "refs/tags/"

	dirtyCheckoutMessage = "Your local changes would be overwritten by checkout."
	stashCheckoutLabel   = "Stash & Checkout"
	migrateLabel         = "Migrate Changes"
	forceCheckoutLabel   = "Force Checkout"
	deleteBranchLabel    = "Delete Branch"
)

var worktreeBranchUsed = regexp.MustCompile("fatal: '([^']+)' is already used by worktree at '([^']+)'")

type branchAction struct {
	label     string
	danger    bool
	disabled  bool
	separator bool
	run       func()
}

func quoted(s string) string { return "'" + s + "'" }

func (g *Git) branchActions(e branchEntry) []branchAction {
	cur := g.currentBranch()
	curLabel := quoted(g.headLabel())
	name := quoted(e.name)
	busy := g.busy.Get() != ""
	sep := branchAction{separator: true}
	var acts []branchAction
	add := func(a ...branchAction) { acts = append(acts, a...) }
	if e.branch.Current {
		add(
			branchAction{label: "New Branch from " + name + "...", run: func() { g.newBranch(e.name) }},
			branchAction{label: "Push...", disabled: busy, run: g.openPush},
			branchAction{label: "Update", disabled: busy || e.branch.Upstream == "", run: g.pull},
			sep,
			branchAction{label: "Rename...", run: func() { g.renameBranch(e.name) }},
		)
		return acts
	}
	add(
		branchAction{label: "Checkout", disabled: busy, run: func() { g.checkoutEntry(e, false) }},
		branchAction{label: "New Branch from " + name + "...", run: func() { g.newBranch(e.name) }},
	)
	if e.kind == kindLocal && cur != "" {
		add(branchAction{label: "Checkout and Rebase onto " + curLabel, disabled: busy, run: func() { g.checkoutAndRebase(e.name, cur) }})
	}
	add(
		sep,
		branchAction{label: "Compare with " + curLabel, disabled: cur == "" && g.status() == nil, run: func() { g.compareBranches(headRev, e.name) }},
		branchAction{label: "Show Diff with Working Tree", run: func() { g.compareWithLocal(e.name) }},
		sep,
	)
	if e.kind != kindTag {
		add(branchAction{label: "Rebase " + curLabel + " onto " + name, disabled: busy, run: func() { g.rebaseOnto(e.name) }})
	}
	add(branchAction{label: "Merge " + name + " into " + curLabel, disabled: busy, run: func() { g.mergeInto(e.name) }})
	if e.kind != kindTag {
		add(branchAction{label: "New Worktree from " + name + "...", run: func() { g.openNewWorktree(e.name) }})
	}
	add(sep)
	switch e.kind {
	case kindLocal:
		add(
			branchAction{label: "Push...", disabled: busy, run: func() { g.pushBranch(e.branch) }},
			branchAction{label: "Rename...", run: func() { g.renameBranch(e.name) }},
			branchAction{label: "Delete", danger: true, disabled: busy, run: func() { g.deleteBranch(e.name) }},
		)
	case kindRemote:
		add(branchAction{label: "Delete", danger: true, disabled: busy, run: func() { g.deleteRemoteBranch(e.name) }})
	case kindTag:
		add(
			branchAction{label: "Push to " + quoted(g.defaultRemote()), disabled: busy || g.defaultRemote() == "", run: func() { g.pushTag(e.name) }},
			branchAction{label: "Delete", danger: true, disabled: busy, run: func() { g.deleteTag(e.name) }},
			branchAction{label: "Delete on Remote", danger: true, disabled: busy || g.defaultRemote() == "", run: func() { g.deleteRemoteTag(g.defaultRemote(), e.name) }},
		)
	}
	return acts
}

func (g *Git) defaultRemote() string {
	if st := g.status(); st != nil && st.Upstream != "" {
		if remote, _, ok := strings.Cut(st.Upstream, "/"); ok {
			return remote
		}
	}
	for _, r := range g.remoteList() {
		if r.Name == defaultRemoteName {
			return r.Name
		}
	}
	if len(g.remoteList()) > 0 {
		return g.remoteList()[0].Name
	}
	return ""
}

type checkoutTarget struct {
	run   func(ctx context.Context, r repo) error
	final bool
	then  func()
}

type checkoutBlock struct {
	dirty  bool
	branch string
	path   string
}

func classifyCheckout(err error) checkoutBlock {
	msg := err.Error()
	if m := worktreeBranchUsed.FindStringSubmatch(msg); m != nil {
		return checkoutBlock{branch: m[1], path: m[2]}
	}
	return checkoutBlock{dirty: strings.Contains(msg, dirtyMarker)}
}

func (b checkoutBlock) blocked() bool { return b.dirty || b.path != "" }

func (g *Git) trackingBranch(remoteBranch string) string {
	for _, b := range g.branchList() {
		if !b.Remote && b.Upstream == remoteBranch {
			return b.Name
		}
	}
	return ""
}

func (g *Git) checkoutEntry(e branchEntry, detached bool) {
	name := e.name
	switch {
	case detached && e.kind != kindTag:
		g.checkoutRef(e.oid(), true)
	case detached:
		g.checkoutRef(name, true)
	case e.kind == kindRemote:
		if local := g.trackingBranch(name); local != "" {
			g.checkoutRef(local, false)
			return
		}
		g.runCheckout(checkoutTarget{run: func(ctx context.Context, r repo) error { return r.CheckoutNewTracking(ctx, name) }})
	default:
		g.checkoutRef(name, false)
	}
}

func (g *Git) checkoutRef(ref string, detached bool) {
	g.runCheckout(checkoutTarget{run: func(ctx context.Context, r repo) error {
		if detached {
			return r.CheckoutDetached(ctx, ref)
		}
		return r.Checkout(ctx, ref, false)
	}})
}

func (g *Git) runCheckout(t checkoutTarget) {
	var block checkoutBlock
	g.do(op{
		title:  "Checkout",
		banner: true,
		run: func(ctx context.Context, r repo, _ func(string)) (git.OpResult, error) {
			err := t.run(ctx, r)
			if err == nil || t.final {
				return git.OpResult{}, err
			}
			if block = classifyCheckout(err); block.blocked() {
				return git.OpResult{}, nil
			}
			return git.OpResult{}, err
		},
		done: func(git.OpResult) {
			switch {
			case block.dirty:
				g.offerDirtyCheckout(t)
			case block.path != "":
				g.worktreeInUse(fmt.Sprintf("Branch \"%s\" is already checked out in the worktree at \"%s\".", block.branch, block.path), block.path)
			default:
				g.headChanged()
				if t.then != nil {
					t.then()
				}
			}
		},
	})
}

func (g *Git) offerDirtyCheckout(t checkoutTarget) {
	t.final = true
	g.choose(question{
		message: dirtyCheckoutMessage,
		actions: []string{stashCheckoutLabel, migrateLabel, forceCheckoutLabel},
	}, func(i int) {
		if i == 2 {
			g.cleanAllThen(func() { g.runCheckout(t) })
			return
		}
		if i == 1 {
			t.then = func() { g.applyLatestStash(true) }
		}
		g.stashChanges(stashRequest{untracked: true}, func() { g.runCheckout(t) })
	})
}

func (g *Git) cleanAllThen(done func()) {
	st := g.status()
	if st == nil {
		return
	}
	rows := changeGroups(st)[groupChanges]
	if len(rows) == 0 {
		done()
		return
	}
	p := planRollback(rows)
	discard := func(rows []changeRow) {
		plan := planRollback(rows)
		g.doSimple("Discard", func(ctx context.Context, r repo) error {
			if err := r.UnstageFiles(ctx, plan.unstage...); err != nil {
				return err
			}
			if err := r.Discard(ctx, plan.discard...); err != nil {
				return err
			}
			return r.DiscardUntracked(ctx, plan.untracked...)
		}, func() {
			g.reloadBuffers(append(plan.discard, plan.untracked...))
			done()
		})
	}
	var tracked []changeRow
	for _, row := range rows {
		if !row.untracked() {
			tracked = append(tracked, row)
		}
	}
	trackedText, trackedAction := fmt.Sprintf("Are you sure you want to discard ALL changes in %d files?", len(tracked)), fmt.Sprintf("Discard All %d Files", len(tracked))
	if len(tracked) == 1 {
		trackedText, trackedAction = fmt.Sprintf("Are you sure you want to discard changes in '%s'?", filepath.Base(tracked[0].file.Path)), "Discard File"
	}
	const irreversible = "\n\nThis is IRREVERSIBLE!\nYour current working set will be FOREVER LOST if you proceed."
	switch {
	case len(p.untracked) == 0:
		g.confirm(question{message: trackedText + irreversible, action: trackedAction, destructive: true}, func() { discard(rows) })
	case len(tracked) == 0:
		g.confirm(question{message: fmt.Sprintf("Are you sure you want to DELETE the %d untracked files?", len(p.untracked)), action: fmt.Sprintf("Delete All %d Files", len(p.untracked)), destructive: true}, func() { discard(rows) })
	default:
		g.choose(question{
			message: fmt.Sprintf("Are you sure you want to DELETE the %d untracked files?\n\n%s%s", len(p.untracked), trackedText, irreversible),
			actions: []string{fmt.Sprintf("Discard All %d Tracked Files", len(tracked)), fmt.Sprintf("Discard All %d Files", len(rows))},
		}, func(i int) {
			if i == 0 {
				discard(tracked)
				return
			}
			discard(rows)
		})
	}
}

func (g *Git) checkoutRevision() {
	g.h.Ask("Checkout Tag or Revision", "Checkout", "", func(rev string) error {
		rev = strings.TrimSpace(rev)
		if err := checkName(rev); err != nil {
			return err
		}
		g.checkoutRef(rev, false)
		return nil
	})
}

func (g *Git) checkoutAndRebase(name, onto string) {
	g.do(op{
		title:  "Rebase",
		banner: true,
		run: func(ctx context.Context, r repo, _ func(string)) (git.OpResult, error) {
			if name != "" {
				if err := r.Checkout(ctx, name, false); err != nil {
					return git.OpResult{}, err
				}
			}
			return r.Rebase(ctx, onto)
		},
		done: func(git.OpResult) { g.headChanged() },
	})
}

func (g *Git) openMerge() {
	g.openRefs(refSpec{
		title:       mergeTitle,
		placeholder: "Select a branch or tag to merge from",
		query:       refQuery{kinds: allRefKinds, skip: g.currentRefSkip()},
		pick:        func(e branchEntry) { g.mergeInto(e.name) },
	})
}

func (g *Git) openRebasePicker() {
	q := refQuery{kinds: []branchKind{kindLocal, kindRemote}, skip: g.currentRefSkip()}
	if st := g.status(); st != nil {
		q.upstream = st.Upstream
	}
	g.openRefs(refSpec{
		title:       rebaseTitle,
		placeholder: "Select a branch to rebase onto",
		query:       q,
		pick:        func(e branchEntry) { g.rebaseOnto(e.name) },
	})
}

func (g *Git) rebaseOnto(ref string) {
	g.checkoutAndRebase("", ref)
}

func (g *Git) mergeInto(ref string) {
	g.do(op{
		title:  "Merge",
		banner: true,
		run: func(ctx context.Context, r repo, _ func(string)) (git.OpResult, error) {
			return r.Merge(ctx, ref, git.MergeOptions{})
		},
		done: func(git.OpResult) { g.headChanged() },
	})
}

func (g *Git) renameBranch(name string) {
	g.promptBranchName(name, func(next string) {
		g.doSimple("Rename Branch", func(ctx context.Context, r repo) error { return r.RenameBranch(ctx, name, next) }, g.headChanged)
	})
}

func (g *Git) refsChanged() {
	if g.log.started {
		g.log.reload()
	}
	g.reloadGraphIfStarted()
}

func (g *Git) openDeleteBranch(remote bool) {
	spec := refSpec{
		title:       deleteBranchTitle,
		placeholder: "Select a branch to delete",
		query:       refQuery{kinds: []branchKind{kindLocal}, skip: g.currentRefSkip()},
		pick:        func(e branchEntry) { g.deleteBranch(e.name) },
	}
	if remote {
		spec.title, spec.placeholder = deleteRemoteBranchTitle, "Select a remote branch to delete"
		spec.query.kinds = []branchKind{kindRemote}
		spec.pick = func(e branchEntry) { g.deleteRemoteBranch(e.name) }
	}
	g.openRefs(spec)
}

func (g *Git) deleteBranch(name string) {
	unmerged := false
	g.do(op{
		title: "Delete Branch",
		run: func(ctx context.Context, r repo, _ func(string)) (git.OpResult, error) {
			err := r.DeleteBranch(ctx, name, false)
			if err != nil && strings.Contains(err.Error(), notMergedMarker) {
				unmerged = true
				return git.OpResult{}, nil
			}
			return git.OpResult{}, err
		},
		done: func(git.OpResult) {
			if !unmerged {
				g.refsChanged()
				return
			}
			g.confirm(question{
				message:     fmt.Sprintf("The branch \"%s\" is not fully merged. Delete anyway?", name),
				action:      deleteBranchLabel,
				destructive: true,
			}, func() {
				g.doSimple("Delete Branch", func(ctx context.Context, r repo) error { return r.DeleteBranch(ctx, name, true) }, g.refsChanged)
			})
		},
	})
}

func (g *Git) deleteRemoteBranch(name string) {
	remote, branch, ok := strings.Cut(name, "/")
	if !ok {
		return
	}
	g.deleteRemoteRef("Delete Remote Branch", remote, branch)
}

func (g *Git) deleteRemoteRef(title, remote, ref string) {
	g.do(op{
		title:   title,
		banner:  true,
		network: true,
		run: func(ctx context.Context, r repo, _ func(string)) (git.OpResult, error) {
			return git.OpResult{}, r.DeleteRemoteRef(ctx, remote, ref)
		},
	})
}

func (g *Git) pushBranch(b git.Branch) {
	remote := g.defaultRemote()
	if remote == "" {
		g.openPush()
		return
	}
	g.do(op{
		title:   "Push",
		banner:  true,
		network: true,
		run: func(ctx context.Context, r repo, progress func(string)) (git.OpResult, error) {
			return git.OpResult{}, r.Push(ctx, git.PushOptions{Remote: remote, Branch: b.Name, SetUpstream: b.Upstream == "", Progress: progress})
		},
	})
}

func (g *Git) pushTag(name string) {
	remote := g.defaultRemote()
	g.do(op{
		title:   "Push Tag",
		banner:  true,
		network: true,
		run: func(ctx context.Context, r repo, _ func(string)) (git.OpResult, error) {
			return git.OpResult{}, r.PushRef(ctx, remote, tagsPrefix+name)
		},
	})
}

func (g *Git) deleteTag(name string) {
	g.doSimple("Delete Tag", func(ctx context.Context, r repo) error { return r.DeleteTag(ctx, name) }, func() {
		g.loadTags()
		g.refsChanged()
	})
}
