package gitui

import (
	"strings"

	"github.com/ZerGo0/editor/internal/git"
)

const (
	checkoutTitle           = "Checkout to..."
	checkoutDetachedTitle   = "Checkout to (Detached)..."
	branchFromTitle         = "Create Branch From..."
	deleteBranchTitle       = "Delete Branch..."
	deleteRemoteBranchTitle = "Delete Remote Branch..."
	deleteTagTitle          = "Delete Tag..."
	deleteRemoteTagTitle    = "Delete Remote Tag..."
	mergeTitle              = "Merge..."
	rebaseTitle             = "Rebase Branch..."
	removeRemoteTitle       = "Remove Remote"
	createWorktreeTitle     = "Create Worktree..."
	deleteWorktreeTitle     = "Delete Worktree..."
	stashLabel              = "Stash"
	cherryPickPrompt        = "Please provide the commit hash"
)

var refActions = []Action{
	{ID: "git.checkout", Title: checkoutTitle, Category: category},
	{ID: "git.checkoutDetached", Title: checkoutDetachedTitle, Category: category},
	{ID: "git.branch", Title: "Create Branch...", Category: category},
	{ID: "git.branchFrom", Title: branchFromTitle, Category: category},
	{ID: "git.renameBranch", Title: "Rename Branch...", Category: category},
	{ID: "git.deleteBranch", Title: deleteBranchTitle, Category: category},
	{ID: "git.deleteRemoteBranch", Title: deleteRemoteBranchTitle, Category: category},
	{ID: "git.merge", Title: mergeTitle, Category: category},
	{ID: "git.mergeAbort", Title: "Abort Merge", Category: category},
	{ID: "git.rebase", Title: rebaseTitle, Category: category},
	{ID: "git.cherryPick", Title: "Cherry Pick...", Category: category},
	{ID: "git.cherryPickAbort", Title: "Abort Cherry Pick", Category: category},
	{ID: "git.createTag", Title: "Create Tag...", Category: category},
	{ID: "git.deleteTag", Title: deleteTagTitle, Category: category},
	{ID: "git.deleteRemoteTag", Title: deleteRemoteTagTitle, Category: category},
	{ID: "git.addRemote", Title: "Add Remote...", Category: category},
	{ID: "git.removeRemote", Title: removeRemoteTitle, Category: category},
	{ID: "git.stash", Title: stashLabel, Category: category},
	{ID: "git.stashIncludeUntracked", Title: "Stash (Include Untracked)", Category: category},
	{ID: "git.stashStaged", Title: "Stash Staged", Category: category},
	{ID: "git.stashPop", Title: "Pop Stash...", Category: category},
	{ID: "git.stashPopLatest", Title: "Pop Latest Stash", Category: category},
	{ID: "git.stashApply", Title: "Apply Stash...", Category: category},
	{ID: "git.stashApplyLatest", Title: "Apply Latest Stash", Category: category},
	{ID: "git.stashDrop", Title: "Drop Stash...", Category: category},
	{ID: "git.stashDropAll", Title: "Drop All Stashes...", Category: category},
	{ID: "git.stashView", Title: "View Stash...", Category: category},
	{ID: "git.createWorktree", Title: createWorktreeTitle, Category: category},
	{ID: "git.deleteWorktree", Title: deleteWorktreeTitle, Category: category},
	{ID: "git.openWorktree", Title: openWorktreeLabel, Category: category},
	{ID: "git.openWorktreeInNewWindow", Title: openWorktreeNew, Category: category},
	{ID: cloneRecursiveCommand, Title: "Clone (Recursive)", Category: category},
}

func (g *Git) refCommands(table map[string]func()) {
	for id, run := range map[string]func(){
		"git.checkout":              g.openBranches,
		"git.checkoutDetached":      func() { g.openCheckout(true) },
		"git.branch":                func() { g.newBranch("") },
		"git.branchFrom":            func() { g.pickBranchFrom("") },
		"git.renameBranch":          func() { g.renameBranch(g.currentBranch()) },
		"git.deleteBranch":          func() { g.openDeleteBranch(false) },
		"git.deleteRemoteBranch":    func() { g.openDeleteBranch(true) },
		"git.merge":                 g.openMerge,
		"git.mergeAbort":            g.runAbort,
		"git.rebase":                g.openRebasePicker,
		"git.cherryPick":            g.cherryPickPrompt,
		"git.cherryPickAbort":       g.runAbort,
		"git.createTag":             func() { g.newTag("") },
		"git.deleteTag":             g.openDeleteTag,
		"git.deleteRemoteTag":       g.openDeleteRemoteTag,
		"git.addRemote":             g.addRemoteFromURL,
		"git.removeRemote":          g.removeRemoteFromPicker,
		"git.stash":                 func() { g.stashChanges(stashRequest{}, nil) },
		"git.stashIncludeUntracked": func() { g.stashChanges(stashRequest{untracked: true}, nil) },
		"git.stashStaged":           func() { g.stashChanges(stashRequest{staged: true}, nil) },
		"git.stashPop": func() {
			g.pickStash("Pop Stash...", "Pick a stash to pop", func(st git.Stash) { g.applyStash(st.Index, true) })
		},
		"git.stashPopLatest": func() { g.applyLatestStash(true) },
		"git.stashApply": func() {
			g.pickStash("Apply Stash...", "Pick a stash to apply", func(st git.Stash) { g.applyStash(st.Index, false) })
		},
		"git.stashApplyLatest":        func() { g.applyLatestStash(false) },
		"git.stashDrop":               func() { g.pickStash("Drop Stash...", "Pick a stash to drop", g.dropStash) },
		"git.stashDropAll":            g.dropAllStashes,
		"git.stashView":               func() { g.pickStash("View Stash...", "Pick a stash to view", g.showStash) },
		"git.createWorktree":          g.startCreateWorktree,
		"git.deleteWorktree":          g.openDeleteWorktree,
		"git.openWorktree":            func() { g.openFolderAt(g.repo.WorkDir(), false) },
		"git.openWorktreeInNewWindow": func() { g.openFolderAt(g.repo.WorkDir(), true) },
		cloneRecursiveCommand:         g.cloneRecursively,
	} {
		table[id] = run
	}
}

func (g *Git) cherryPickPrompt() {
	g.h.Ask(cherryPickPrompt, promptAction, "", func(input string) error {
		hash := strings.TrimSpace(input)
		if hash == "" {
			return nil
		}
		if err := checkName(hash); err != nil {
			return err
		}
		g.cherryPick(hash)
		return nil
	})
}
