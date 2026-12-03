package gitui

import (
	"github.com/ZerGo0/editor/internal/design/action"
	"github.com/ZerGo0/editor/internal/icons"
	"github.com/egoist/mygo/ui"
)

const titleOpenChangeCommand = "git.openChange"

func (g *Git) EditorTitleActions(c *ui.Context, path string) {
	if !g.ready() || g.snap.status == nil {
		return
	}
	if rel, ok := g.paths.rel(path); ok && len(g.statusRows(rel)) > 0 {
		action.CommandIconButton(c, icons.MovedCode, titleOpenChangeCommand)
	}
}
