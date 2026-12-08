package gitui

import (
	"context"
	"fmt"
	"strings"
	"time"

	"github.com/ZerGo0/editor/internal/applog"
	"github.com/ZerGo0/editor/internal/ghshared"
	"github.com/ZerGo0/editor/internal/git"
	"github.com/ZerGo0/editor/internal/icons"
)

const (
	stashMessagePrompt  = "Optionally provide a stash message"
	saveAndStashLabel   = "Save All & Stash"
	stashAnywayLabel    = "Stash Anyway"
	confirmYes          = "Yes"
	noStashesMessage    = "There are no stashes in the repository."
	noStashesRow        = "This repository has no stashes."
	noChangesMessage    = "There are no changes to stash."
	noStagedMessage     = "There are no staged changes to stash."
	unbornStashMessage  = "The repository does not have any commits. Please make an initial commit before creating a stash."
	unbornStashMarker   = "You do not have the initial commit yet"
	stashConflictNotice = "There are merge conflicts while applying the stash. Please resolve them before committing your changes."
)

type stashRequest struct {
	untracked bool
	staged    bool
}

func (g *Git) stashChanges(req stashRequest, done func()) {
	st := g.status()
	if st == nil {
		return
	}
	staged := st.CountStaged()
	switch {
	case req.staged && staged == 0:
		g.h.Notify(noStagedMessage)
		return
	case !req.staged && staged == 0 && st.CountUnstaged() == 0 && (!req.untracked || st.CountUntracked() == 0):
		g.h.Notify(noChangesMessage)
		return
	}
	g.promptToSaveFiles(g.settings.Peek().SaveBeforeStash, stashSavePrompt, func(bool, []string) {
		g.h.Ask(stashMessagePrompt, stashLabel, "", func(message string) error {
			g.runStash(req, message, done)
			return nil
		})
	})
}

func (g *Git) runStash(req stashRequest, message string, done func()) {
	unborn := false
	g.do(op{
		title:  stashLabel,
		banner: true,
		run: func(ctx context.Context, r repo, _ func(string)) (git.OpResult, error) {
			_, err := r.StashPush(ctx, message, req.untracked, req.staged)
			if err != nil && strings.Contains(err.Error(), unbornStashMarker) {
				unborn = true
				return git.OpResult{}, nil
			}
			return git.OpResult{}, err
		},
		done: func(git.OpResult) {
			if unborn {
				g.h.Notify(unbornStashMessage)
				return
			}
			g.reloadAllBuffers()
			if done != nil {
				done()
			}
		},
	})
}

func (g *Git) withStashes(then func([]git.Stash)) {
	r := g.repo
	applog.Go(func() {
		stashes, err := r.Stashes(g.ctx)
		g.post(func() {
			if err != nil {
				g.showError("Cannot load the stashes", err)
				return
			}
			then(stashes)
		})
	})
}

func (g *Git) pickStash(title, placeholder string, then func(git.Stash)) {
	g.withStashes(func(stashes []git.Stash) {
		items := make([]pickItem, 0, len(stashes))
		now := time.Now()
		for _, st := range stashes {
			items = append(items, pickItem{
				label:       fmt.Sprintf("#%d: %s", st.Index, st.Message),
				description: ghshared.RelativeTime(now, st.Time),
				icon:        icons.Stash,
				run:         func() { then(st) },
			})
		}
		if len(items) == 0 {
			items = append(items, pickItem{label: noStashesRow, icon: icons.Info})
		}
		g.openItems(title, placeholder, items)
	})
}

func (g *Git) applyLatestStash(pop bool) {
	g.withStashes(func(stashes []git.Stash) {
		if len(stashes) == 0 {
			g.h.Notify(noStashesMessage)
			return
		}
		g.applyStash(git.StashLatest, pop)
	})
}

func (g *Git) applyStash(index int, pop bool) {
	title := "Apply Stash"
	if pop {
		title = "Pop Stash"
	}
	g.do(op{
		title:  title,
		banner: true,
		run: func(ctx context.Context, r repo, _ func(string)) (git.OpResult, error) {
			return r.StashApply(ctx, index, pop)
		},
		done:     func(git.OpResult) { g.reloadAllBuffers() },
		conflict: stashConflictNotice,
	})
}

func (g *Git) dropStash(st git.Stash) {
	g.confirm(question{
		message: fmt.Sprintf("Are you sure you want to drop the stash: %s?", st.Message),
		action:  confirmYes,
	}, func() {
		g.doSimple("Drop Stash", func(ctx context.Context, r repo) error { return r.StashDrop(ctx, st.Index) }, nil)
	})
}

func (g *Git) dropAllStashes() {
	g.withStashes(func(stashes []git.Stash) {
		if len(stashes) == 0 {
			g.h.Notify(noStashesMessage)
			return
		}
		message := "Are you sure you want to drop ALL stashes? There is 1 stash that will be subject to pruning, and MAY BE IMPOSSIBLE TO RECOVER."
		if len(stashes) > 1 {
			message = fmt.Sprintf("Are you sure you want to drop ALL stashes? There are %d stashes that will be subject to pruning, and MAY BE IMPOSSIBLE TO RECOVER.", len(stashes))
		}
		g.confirm(question{message: message, action: confirmYes}, func() {
			g.doSimple("Drop All Stashes", func(ctx context.Context, r repo) error { return r.StashClear(ctx) }, nil)
		})
	})
}

func (g *Git) showStash(st git.Stash) {
	if st.Index < 0 {
		return
	}
	g.openPatchTab("git-stash:"+st.OID, "Stash: "+git.FirstLine(st.Message), func(ctx context.Context, r repo) ([]patchItem, error) {
		fds, err := r.StashShow(ctx, st.Index)
		if err != nil {
			return nil, err
		}
		return fileDiffItems(fds), nil
	})
}
