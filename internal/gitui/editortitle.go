package gitui

import (
	"github.com/ZerGo0/editor/internal/design/action"
	"github.com/ZerGo0/editor/internal/icons"
	"github.com/egoist/mygo/ui"
)

const titleOpenChangeCommand = "git.openChange"

func (g *Git) EditorTitleActions(path string) {
	ui.Show(func() bool { return g.hasChanges(path) }, func() {
		action.CommandIconButton(icons.MovedCode, titleOpenChangeCommand)
	})
}

func (g *Git) hasChanges(path string) bool {
	if !g.ready() || g.status() == nil {
		return false
	}
	rel, ok := g.paths.rel(path)
	return ok && len(g.statusRows(rel)) > 0
}
