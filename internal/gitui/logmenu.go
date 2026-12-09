package gitui

import (
	"github.com/ZerGo0/editor/internal/git"
	"github.com/egoist/mygo/ui"
)

func (s *logState) commitMenu(m *ui.Menu, cm git.Commit) {
	s.g.commitActions(m, cm)
	m.Separator()
	root := len(cm.Parents) == 0
	m.Item("Go to Parent Commit").Disabled(root).OnClick(func() {
		s.focusCommit(cm.Parents[0])
	})
	child := s.childOf(cm.OID)
	m.Item("Go to Child Commit").Disabled(child < 0).OnClick(func() {
		commits := s.data.Peek().commits
		if child >= len(commits) {
			return
		}
		s.selected.Set(commits[child].OID)
		s.scrollTo(commits[child].OID, child, 0)
	})
}

func (g *Git) commitActions(m *ui.Menu, cm git.Commit) {
	c := ui.Current()
	busy := g.busy.Peek() != ""
	root := len(cm.Parents) == 0
	merge := len(cm.Parents) > 1
	head := g.status() != nil && g.status().OID == cm.OID
	m.Item("Copy Revision Number").Shortcut(copyRevisionMods, copyRevisionKey).OnClick(func() {
		c.WriteClipboard(cm.OID)
	})
	m.Item("Create Patch").OnClick(func() {
		g.copyCommitPatch(cm)
	})
	m.Item("Show Changes").OnClick(func() {
		g.openCommitTab(cm)
	})
	m.Item("Compare with Local").OnClick(func() {
		g.compareWithLocal(cm.OID)
	})
	m.Separator()
	m.Item("Cherry-Pick").Disabled(busy).OnClick(func() {
		g.cherryPick(cm.OID)
	})
	m.Item("Checkout Revision").Disabled(busy).OnClick(func() {
		g.checkoutRef(cm.OID, false)
	})
	m.Submenu("Reset Current Branch to Here", func(m *ui.Menu) {
		for _, mode := range resetModes {
			m.Item(mode.label).Subtitle(mode.detail).Disabled(busy).OnClick(func() {
				g.resetTo(cm.OID, mode)
			})
		}
	})
	m.Item("Revert Commit").Disabled(busy).OnClick(func() {
		g.revertCommit(cm)
	})
	m.Item("Undo Commit").Disabled(busy || !head || root || merge).OnClick(func() {
		g.undoCommit(cm)
	})
	m.Item("Edit Commit Message...").Shortcut(0, ui.KeyF2).Disabled(busy || root || merge).OnClick(func() {
		g.rewordCommit(cm)
	})
	m.Item("Drop Commit").Danger().Disabled(busy || root || merge).OnClick(func() {
		g.dropCommit(cm)
	})
	m.Item("Interactively Rebase from Here...").Disabled(busy || root || merge).OnClick(func() {
		g.openRebase(cm.Parents[0])
	})
	m.Item("Push All up to Here...").Disabled(busy).OnClick(func() {
		g.pushUpTo(cm)
	})
	m.Separator()
	m.Item("Create Branch...").OnClick(func() {
		g.newBranch(cm.OID)
	})
	m.Item("Create Tag...").OnClick(func() {
		g.newTag(cm.OID)
	})
}

func (s *logState) childOf(oid string) int {
	commits := s.data.Peek().commits
	at := -1
	for i, c := range commits {
		if c.OID == oid {
			at = i
			break
		}
	}
	for i := at - 1; i >= 0; i-- {
		for _, p := range commits[i].Parents {
			if p == oid {
				return i
			}
		}
	}
	return -1
}
