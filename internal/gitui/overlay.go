package gitui

import "github.com/egoist/mygo/ui"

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
}
