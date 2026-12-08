package gitui

import (
	"github.com/ZerGo0/editor/internal/design/action"
	"github.com/ZerGo0/editor/internal/icons"
)

const titleOpenChangeCommand = "git.openChange"

func (g *Git) EditorTitleActions(path string) {
	if !g.ready() || g.status() == nil {
		return
	}
	if rel, ok := g.paths.rel(path); ok && len(g.statusRows(rel)) > 0 {
		action.CommandIconButton(icons.MovedCode, titleOpenChangeCommand)
	}
}
