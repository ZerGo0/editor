package gitui

import "github.com/egoist/mygo/ui"

func (g *Git) closeWhenUnavailable(open *ui.Signal[bool]) {
	ui.Watch(func() bool { return open.Get() && !g.ready() }, func(stale, _ bool) {
		if stale {
			open.Set(false)
		}
	})
}

func (g *Git) DialogOpen() bool {
	return g.branches.open.Get() || g.change.open.Get() || g.push.open.Get() || g.shelf.open.Get() || g.rebase.open.Get() ||
		g.conflicts.open.Get() || g.worktrees.open.Get() || g.submodules.open.Get() || g.remotes.open.Get()
}

func (g *Git) Overlay() {
	c := ui.Current()
	ui.Watch(g.clipboard.Get, func(text, _ string) {
		if text == "" {
			return
		}
		c.WriteClipboard(text)
		g.clipboard.Set("")
	})
	g.branchesPopup()
	g.changePopup()
	g.pushDialog()
	g.shelfDialog()
	g.rebaseDialog()
	g.conflictsDialog()
	g.worktreesDialog()
	g.submodulesDialog()
	g.remotesDialog()
	g.quickPickPopup()
}
