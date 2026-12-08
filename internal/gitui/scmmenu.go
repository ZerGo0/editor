package gitui

import (
	"github.com/ZerGo0/editor/internal/design/action"
	"github.com/ZerGo0/editor/internal/icons"
	"github.com/egoist/mygo/ui"
)

func (g *Git) TitleActions() {
	ui.Show(g.ready, func() {
		iconButton(commitLabel, icons.Check, func() bool { return g.isBusy() || g.status() == nil }, func() { g.startCommit(commitOpts{}) })
		iconButton("Refresh", icons.Refresh, nil, g.refreshNow)
		action.MenuIconButton(icons.More, "More Actions...", action.IconOptions{}, g.moreMenu)
	})
}

func (g *Git) actionTitle(id string) string {
	for _, a := range Actions {
		if a.ID == id {
			return a.Title
		}
	}
	return id
}

func (g *Git) menuRun(m *ui.Menu, id string, disabled bool) {
	m.Item(g.actionTitle(id)).Disabled(disabled).OnClick(func() {
		g.Run(id)
	})
}

func (g *Git) moreMenu(m *ui.Menu) {
	busy := g.busy.Get() != ""
	m.Submenu("View & Sort", g.viewSortMenu)
	m.Separator()
	for _, id := range []string{"git.pull", "git.push", cloneCommand, "git.checkout", "git.fetch"} {
		g.menuRun(m, id, busy && id != cloneCommand)
	}
	m.Separator()
	m.Submenu("Commit", g.commitMenu)
	m.Submenu("Changes", func(m *ui.Menu) {
		groups := changeGroups(g.status())
		g.menuRun(m, "git.stageAll", busy || len(groups[groupChanges]) == 0)
		g.menuRun(m, "git.unstageAll", busy || len(groups[groupStaged]) == 0)
		g.menuRun(m, "git.cleanAll", busy || len(groups[groupChanges]) == 0)
		m.Separator()
		g.menuRun(m, "git.shelve", busy)
		g.menuRun(m, "git.shelf", false)
	})
	m.Submenu("Pull, Push", func(m *ui.Menu) {
		g.menuGroups(m, busy, [][]string{
			{"git.sync", "git.syncRebase"},
			{"git.pull", "git.pullRebase", "git.pullFrom"},
			g.pushIDs(),
			{"git.fetch", "git.fetchPrune", "git.fetchAll"},
			{"git.update"},
		})
	})
	m.Submenu("Branch", func(m *ui.Menu) {
		g.menuGroups(m, busy, [][]string{
			{"git.merge", "git.rebase"},
			{"git.branch", "git.branchFrom"},
			{"git.renameBranch", "git.deleteBranch", "git.deleteRemoteBranch"},
			{"git.publish"},
			{"git.rebaseInteractive", "git.checkoutRevision", "git.compareWithBranch"},
		})
	})
	m.Submenu("Remote", func(m *ui.Menu) { g.menuGroups(m, busy, [][]string{{"git.addRemote", "git.removeRemote"}}) })
	m.Submenu("Stash", func(m *ui.Menu) {
		g.menuGroups(m, busy, [][]string{
			{"git.stash", "git.stashIncludeUntracked", "git.stashStaged"},
			{"git.stashApplyLatest", "git.stashApply"},
			{"git.stashPopLatest", "git.stashPop"},
			{"git.stashDrop", "git.stashDropAll"},
			{"git.stashView"},
		})
	})
	m.Submenu("Tags", func(m *ui.Menu) {
		g.menuGroups(m, busy, [][]string{{"git.createTag", "git.deleteTag", "git.deleteRemoteTag"}, {"git.pushTags"}})
	})
	m.Submenu("Worktrees", func(m *ui.Menu) { g.menuGroups(m, false, [][]string{{"git.createWorktree"}, {"git.worktrees"}}) })
	m.Separator()
	g.menuRun(m, "git.showLog", false)
	g.menuRun(m, "git.annotate", false)
	g.menuRun(m, "git.resolveConflicts", g.conflictCount() == 0)
	g.menuRun(m, "git.submodules", false)
}

func (g *Git) pushIDs() []string {
	if g.settings.Get().AllowForcePush {
		return []string{"git.push", "git.pushForce", "git.pushTo", "git.pushToForce"}
	}
	return []string{"git.push", "git.pushTo"}
}

func (g *Git) menuGroups(m *ui.Menu, disabled bool, groups [][]string) {
	for i, ids := range groups {
		if i > 0 {
			m.Separator()
		}
		for _, id := range ids {
			g.menuRun(m, id, disabled)
		}
	}
}

var sortChoices = []struct {
	key   sortKey
	title string
}{
	{sortName, "Sort Changes by Name"},
	{sortPath, "Sort Changes by Path"},
	{sortStatus, "Sort Changes by Status"},
}

func (g *Git) viewSortMenu(m *ui.Menu) {
	s := &g.changes
	tree, sort := s.tree.Peek(), s.sort.Peek()
	m.Item("View as List").Checked(!tree).OnClick(func() {
		s.setTree(false)
	})
	m.Item("View as Tree").Checked(tree).OnClick(func() {
		s.setTree(true)
	})
	m.Separator()
	for _, choice := range sortChoices {
		m.Item(choice.title).Checked(sort == choice.key).Disabled(tree).OnClick(func() {
			s.setSort(choice.key)
		})
	}
}
